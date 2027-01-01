use super::*;
use crate::components::ui::{FIELD_LABEL, INPUT};

/// Creation modal: name + language + description. The code starts from the
/// language skeleton (`handle` mandatory) — version 1 is created by the
/// POST, the editor opens directly on it.
#[component]
pub(super) fn CreateFunctionModal(on_close: Callback<()>, on_created: Callback<i64>) -> Element {
    let mut name = use_signal(String::new);
    let mut description = use_signal(String::new);
    let mut language = use_signal(|| FunctionLanguage::Js);
    let mut template = use_signal(crate::components::function_templates::TemplateKind::default);
    let mut name_error = use_signal(|| false);
    let mut creating = use_signal(|| false);

    let submit = move |_| {
        let trimmed = name().trim().to_string();
        if trimmed.is_empty() {
            name_error.set(true);
            return;
        }
        creating.set(true);
        let lang = language();
        let params = CreateFunction {
            key: None,
            name: trimmed,
            language: lang,
            description: {
                let value = description().trim().to_string();
                (!value.is_empty()).then_some(value)
            },
            code: crate::components::function_templates::template_code(template(), lang),
            inputs: crate::components::function_templates::template_signature(template()).inputs,
            outputs: crate::components::function_templates::template_signature(template()).outputs,
            note: None,
        };
        spawn(async move {
            match api::functions::create(params).await {
                Ok(detail) => {
                    toasts::success("toast-function-created");
                    on_close.call(());
                    on_created.call(detail.id);
                }
                Err(err) => {
                    creating.set(false);
                    toasts::error(err);
                }
            }
        });
    };

    rsx! {
        FormDialog {
            title: t!("functions-create-title").to_string(),
            submit_label: t!("common-create").to_string(),
            on_close,
            on_submit: submit,
            busy: creating(),
            // `valid` at its default (true): the inline name_error shows
            // after a click — the button must not be locked before.
            label { class: "block",
                span { class: FIELD_LABEL, {t!("functions-field-name")} }
                input {
                    class:
                    if name_error() {
                        "w-full px-3 py-2 border border-red-400 bg-red-50 rounded-lg text-sm"
                    } else {
                        "w-full px-3 py-2 border border-gray-300 rounded-lg text-sm"
                    },
                    r#type: "text",
                    value: "{name}",
                    oninput: move |event| {
                        name.set(event.value());
                        name_error.set(false);
                    },
                }
                if name_error() {
                    span { class: "text-xs text-red-600 mt-1 block",
                        {t!("functions-field-name-required")}
                    }
                }
            }
            fieldset { class: "flex flex-col gap-2",
                span { class: "text-xs font-medium text-gray-500 mb-1 block",
                    {t!("functions-field-language")}
                }
                div { class: "grid grid-cols-1 sm:grid-cols-3 gap-2.5",
                    for lang_opt in [FunctionLanguage::Starlark, FunctionLanguage::Js, FunctionLanguage::Luau] {
                        {
                            let (title, desc) = match lang_opt {
                                FunctionLanguage::Starlark => {
                                    (t!("functions-lang-starlark"), t!("functions-lang-starlark-desc"))
                                }
                                FunctionLanguage::Js => {
                                    (t!("functions-lang-js"), t!("functions-lang-js-desc"))
                                }
                                FunctionLanguage::Luau => {
                                    (t!("functions-lang-luau"), t!("functions-lang-luau-desc"))
                                }
                            };
                            rsx! {
                                label { class:
                                    if language() == lang_opt {
                                        "flex gap-2.5 p-3 border-2 border-signal-700 bg-signal-50 rounded-xl cursor-pointer"
                                    } else {
                                        "flex gap-2.5 p-3 border border-gray-300 rounded-xl cursor-pointer hover:border-gray-400"
                                    },
                                    input {
                                        r#type: "radio",
                                        name: "fn-lang",
                                        class: "mt-1",
                                        checked: language() == lang_opt,
                                        onchange: move |_| language.set(lang_opt),
                                    }
                                    span { class: "flex flex-col gap-0.5",
                                        span { class: "font-semibold text-base", "{title}" }
                                        span { class: "text-sm text-gray-600", "{desc}" }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            fieldset { class: "flex flex-col gap-2",
                span { class: "text-xs font-medium text-gray-500 mb-1 block",
                    {t!("functions-tpl-title")}
                }
                div { class: "grid grid-cols-1 sm:grid-cols-2 gap-2.5",
                    for kind in crate::components::function_templates::TemplateKind::all() {
                        {
                            let selected = template() == kind;
                            let title = t!(kind.title_key());
                            let sig = t!(kind.sig_key());
                            rsx! {
                                label { class:
                                    if selected {
                                        "flex flex-col gap-1.5 p-3 border-2 border-signal-700 bg-signal-50 rounded-xl cursor-pointer"
                                    } else {
                                        "flex flex-col gap-1.5 p-3 border border-gray-300 rounded-xl cursor-pointer hover:border-gray-400"
                                    },
                                    span { class: "flex items-center gap-2",
                                        input {
                                            r#type: "radio",
                                            name: "fn-tpl",
                                            class: "m-0",
                                            checked: selected,
                                            onchange: move |_| template.set(kind),
                                        }
                                        span { class: "font-semibold text-sm", "{title}" }
                                    }
                                    span { class: "font-mono text-xs text-gray-600", "{sig}" }
                                }
                            }
                        }
                    }
                }
            }
            label { class: "block",
                span { class: FIELD_LABEL, {t!("functions-field-description")} }
                input {
                    class: "{INPUT} w-full",
                    r#type: "text",
                    value: "{description}",
                    oninput: move |event| description.set(event.value()),
                }
            }
        }
    }
}
