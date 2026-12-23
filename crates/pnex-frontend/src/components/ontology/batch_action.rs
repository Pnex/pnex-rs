//! One action on several objects of a type (ontology-evolution.md D1438, D1441): the parameters are
//! given once, then each object is written on its own, all or nothing, with its own answer.

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::ontology::{ActionDef, PropertyKind};
use serde_json::{Map, Value};

use super::action_dialog::{field_error, refusals_of};
use super::property_input::{prop_label, PropertyInput};
use super::ref_search::RefSearch;
use crate::api;
use crate::api::error::ApiError;
use crate::api::error_i18n::localize;
use crate::components::crud::form::FormDialog;
use crate::components::modal::{Modal, MODAL_FOOTER};
use crate::components::ui::{BTN_GHOST, BTN_SECONDARY};
use crate::state::toasts;

/// What became of one object.
#[derive(Clone, PartialEq)]
struct Outcome {
    title: String,
    /// The written run, to undo it.
    run: Option<String>,
    failed: Option<String>,
}

/// Why an object was left as it was, in the reader's language.
fn reason(e: &ApiError) -> String {
    match refusals_of(e) {
        Some(refused) => refused
            .iter()
            .map(|r| super::tr(&r.message, &r.messages))
            .collect::<Vec<_>>()
            .join(" "),
        None => localize(e),
    }
}

#[component]
pub fn BatchActionDialog(
    /// (id, title) of the objects, all of the type of the action.
    objects: Vec<(String, String)>,
    action: ActionDef,
    /// Closed, `true` once something was run.
    on_close: EventHandler<bool>,
) -> Element {
    let doc = use_signal(Map::<String, Value>::new);
    let mut errors = use_signal(Map::<String, Value>::new);
    let mut busy = use_signal(|| false);
    let mut outcomes = use_signal(Vec::<Outcome>::new);
    let name = super::tr(&action.name, &action.names);
    let title = t!("onto-batch-title", action : name, n : objects.len()).to_string();
    if !outcomes.read().is_empty() && !busy() {
        return rsx! {
            BatchDone {
                title,
                outcomes: outcomes(),
                on_close: move |_| on_close.call(true),
            }
        };
    }
    let total = objects.len();
    let (params, key) = (action.params.clone(), action.key.clone());
    rsx! {
        FormDialog {
            title,
            submit_label: t!("onto-action-run").to_string(),
            busy: busy(),
            max_width: "max-w-xl".to_string(),
            // Leaving half way would hide what was already written.
            on_close: move |_| {
                if !busy() {
                    on_close.call(false);
                }
            },
            on_submit: move |_| {
                if let Err((f, tok)) = pnex_core::ontology::schema::check_values(
                    &params,
                    &doc.read(),
                ) {
                    errors.set(Map::from_iter([(f, Value::String(tok))]));
                    return; // A wrong parameter is wrong for each of them: back to the form.
                }
                errors.set(Map::new());
                busy.set(true);
                let (objects, key, body) = (objects.clone(), key.clone(), doc.read().clone());
                spawn(async move {
                    for (id, title) in objects {
                        let res = api::ontology::invoke_action(&id, &key, &body, None).await;
                        if let (Err(e), true) = (&res, outcomes.peek().is_empty()) {
                            if let Some(fields) = super::field_errors(e) {
                                errors.set(fields);
                                break;
                            }
                        }
                        let (run, failed) = match res {
                            Ok(r) => (r.written.then(|| r.invocation_id.to_string()), None),
                            Err(e) => (None, Some(reason(&e))),
                        };
                        outcomes.with_mut(|o| o.push(Outcome { title, run, failed }));
                    }
                    busy.set(false);
                });
            },
            div { class: "space-y-3",
                p { class: "text-sm text-slate", {t!("onto-batch-hint")} }
                if action.confirm {
                    p { class: "text-sm text-amber-700", {t!("onto-action-confirm-hint")} }
                }
                for p in action.params.iter().filter(|p| !p.kind.is_temporal()).cloned() {
                    BatchParam {
                        key: "{p.key}",
                        error: field_error(&errors.read(), &p.key),
                        def: p,
                        doc,
                    }
                }
                if busy() {
                    p { role: "status", class: "text-sm text-slate",
                        {t!("onto-batch-progress", done : outcomes.read().len(), total : total)}
                    }
                }
            }
        }
    }
}

#[component]
fn BatchParam(
    def: pnex_core::ontology::PropertyDef,
    doc: Signal<Map<String, Value>>,
    error: Option<String>,
) -> Element {
    if let PropertyKind::Ref { to_type } = &def.kind {
        let mark = if def.required { " *" } else { "" };
        let label = format!("{}{mark}", prop_label(&def));
        return rsx! {
            RefSearch {
                field: def.key.clone(),
                label,
                to_type: to_type.clone(),
                doc,
                error,
            }
        };
    }
    rsx! {
        PropertyInput { error, def, doc }
    }
}

/// How many were done, which were not and why, and the undo of those written.
#[component]
fn BatchDone(title: String, outcomes: Vec<Outcome>, on_close: EventHandler<()>) -> Element {
    let mut busy = use_signal(|| false);
    let runs: Vec<String> = outcomes.iter().filter_map(|o| o.run.clone()).collect();
    let failed: Vec<(String, String)> = outcomes
        .iter()
        .filter_map(|o| Some((o.title.clone(), o.failed.clone()?)))
        .collect();
    let done = outcomes.len() - failed.len();
    rsx! {
        Modal {
            title,
            max_width: "max-w-xl",
            on_close: move |_| on_close.call(()),
            div { class: "space-y-4", "data-testid": "onto-batch-done",
                p { role: "status", class: "text-sm text-ink",
                    {t!("onto-batch-done", done : done, total : outcomes.len())}
                }
                if !failed.is_empty() {
                    ul { class: "space-y-1 text-sm text-alarm",
                        for (i, (object, why)) in failed.into_iter().enumerate() {
                            li { key: "{i}",
                                {t!("common-quoted-message", name : object, message : why)}
                            }
                        }
                    }
                }
                div { class: MODAL_FOOTER,
                    if !runs.is_empty() {
                        button {
                            class: BTN_GHOST,
                            r#type: "button",
                            disabled: busy(),
                            "data-testid": "onto-batch-undo",
                            onclick: move |_| {
                                let runs = runs.clone();
                                busy.set(true);
                                spawn(async move {
                                    let mut kept = 0;
                                    for run in &runs {
                                        if api::ontology::undo_action(run).await.is_err() {
                                            kept += 1;
                                        }
                                    }
                                    if kept == 0 {
                                        toasts::success(t!("onto-action-undone").to_string());
                                    } else {
                                        toasts::error(t!("onto-batch-undo-kept", n : kept).to_string());
                                    }
                                    on_close.call(());
                                });
                            },
                            {t!("onto-action-undo")}
                        }
                    }
                    button {
                        class: BTN_SECONDARY,
                        r#type: "button",
                        disabled: busy(),
                        onclick: move |_| on_close.call(()),
                        {t!("common-close")}
                    }
                }
            }
        }
    }
}
