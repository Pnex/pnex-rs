//! Invocation dialog of an ontology action (D183), shared by the object
//! page and the assistant's proposals: the parameters (pre-filled when the
//! assistant proposed them), then an explicit human click. The server
//! applies the declared writes, then dispatches to the deployed flows
//! (D1438); the dialog never acts by itself. Once written, it offers the undo
//! (D1439).

use dioxus::prelude::*;
use dioxus_i18n::t;
use serde_json::{Map, Value};

use crate::api;
use crate::components::crud::form::FormDialog;
use crate::components::modal::{Modal, MODAL_FOOTER};
use crate::components::ontology::property_input::PropertyInput;
use crate::components::ontology::ref_search::RefSearch;
use crate::components::ui::{BTN_GHOST, BTN_SECONDARY};
use crate::state::toasts;
use pnex_core::ontology::action::ActionInvocation;
use pnex_core::ontology::action_write::{ActionCheck, ActionRefusal};
use pnex_core::ontology::api::LinkView;
use pnex_core::ontology::{PropertyDef, PropertyKind};

#[component]
pub fn ActionDialog(
    object_id: String,
    action_key: String,
    #[props(default)] initial: Map<String, Value>,
    /// The application whose screen invokes (app-builder.md D511).
    #[props(default)]
    app_id: Option<String>,
    /// Plays the action in this scenario instead (ontology-evolution.md D1448): nothing real is written.
    #[props(default)]
    scenario: Option<String>,
    /// Lets the person choose an open scenario to play the action in, instead of the real data.
    #[props(default)]
    offer_scenarios: bool,
    on_close: Callback<()>,
    #[props(default)] on_done: Option<Callback<()>>,
) -> Element {
    let oid = object_id.clone();
    let ak = action_key.clone();
    let mut doc = use_signal(move || initial.clone());
    // Titles of the `ref` parameters prefilled from the object's links.
    let mut linked = use_signal(std::collections::BTreeMap::<String, (String, String)>::new);
    let loaded = use_resource(move || {
        let id = oid.clone();
        let ak = ak.clone();
        async move {
            let o = api::ontology::object(&id).await?;
            let t = api::ontology::types().await?;
            let params = t
                .iter()
                .find(|v| v.def.key == o.type_key)
                .and_then(|v| v.def.action(&ak))
                .map(|a| a.params.clone())
                .unwrap_or_default();
            if params
                .iter()
                .any(|p| matches!(p.kind, PropertyKind::Ref { .. }))
            {
                // Without its links the dialog still works, unfilled.
                let links = api::ontology::object_links(&id, None, None, false)
                    .await
                    .unwrap_or_default();
                let found = prefill(&id, &params, &links);
                doc.with_mut(|m| {
                    for (k, (v, _)) in &found {
                        m.entry(k.clone())
                            .or_insert_with(|| Value::String(v.clone()));
                    }
                });
                linked.set(found);
            }
            Ok::<_, api::error::ApiError>((o, t))
        }
    });
    let mut chosen_scenario = use_signal(move || scenario.clone());
    let open_scenarios = use_resource(move || async move {
        match offer_scenarios && crate::state::access::can("ontology:write") {
            true => api::ontology::scenarios().await.unwrap_or_default(),
            false => Vec::new(),
        }
    });
    let mut busy = use_signal(|| false);
    let mut errors = use_signal(Map::<String, Value>::new);
    let mut refused = use_signal(Vec::<ActionRefusal>::new);
    let mut preview = use_signal(|| None::<ActionCheck>);
    let mut done = use_signal(|| None::<ActionInvocation>);

    let loaded_now = loaded.read().clone();
    let found = match loaded_now {
        Some(Ok((object, types))) => types
            .iter()
            .find(|t| t.def.key == object.type_key)
            .and_then(|t| t.def.action(&action_key))
            .cloned()
            .map(|a| (object, a)),
        Some(Err(_)) => None,
        None => return rsx! {},
    };
    let Some((object, action)) = found else {
        return rsx! {
            FormDialog {
                title: action_key.clone(),
                submit_label: t!("onto-action-run").to_string(),
                busy: false,
                valid: false,
                on_close: move |_| on_close.call(()),
                on_submit: move |_| {},
                p { class: "text-sm text-red-600", {t!("err-ontology-not-found")} }
            }
        };
    };
    let params = action.params.clone();
    let title = t!("onto-action-title", action : super::tr(&action.name, &action.names), object : object.title.clone());

    if let Some(run) = done() {
        return rsx! {
            ActionDone {
                title: title.to_string(),
                run,
                on_close: move |_| {
                    if let Some(cb) = on_done {
                        cb.call(());
                    }
                    on_close.call(());
                },
            }
        };
    }
    // The dry run reads the real data, not the scenario.
    let scenario = chosen_scenario();
    let in_scenario = scenario.is_some();
    let open: Vec<(String, String)> = open_scenarios
        .read()
        .iter()
        .flatten()
        .filter(|s| s.status == pnex_core::ontology::scenario::ScenarioStatus::Open)
        .map(|s| (s.id.clone(), s.name.clone()))
        .collect();
    let writes = !action.writes.is_empty() && !in_scenario;
    let (check_id, check_key) = (object_id.clone(), action_key.clone());
    let submit_label = match in_scenario {
        true => t!("scenario-play"),
        false => t!("onto-action-run"),
    };

    rsx! {
        FormDialog {
            title: title.to_string(),
            submit_label: submit_label.to_string(),
            busy: busy(),
            valid: true,
            max_width: "max-w-xl".to_string(),
            on_close: move |_| on_close.call(()),
            on_submit: move |_| {
                // Same validation as the server, before the round trip.
                if let Err((f, tok)) = pnex_core::ontology::schema::check_values(
                    &params,
                    &doc.read(),
                ) {
                    errors.set(Map::from_iter([(f, Value::String(tok))]));
                    return;
                }
                let id = object_id.clone();
                let key = action_key.clone();
                let body = doc.read().clone();
                let app = app_id.clone();
                let into = chosen_scenario();
                refused.set(Vec::new());
                preview.set(None);
                busy.set(true);
                spawn(async move {
                    let res = match into {
                        Some(sc) => {
                            let step = pnex_core::ontology::scenario::ScenarioStepInput {
                                object_id: id.clone(),
                                action: key.clone(),
                                params: body.clone(),
                            };
                            match api::ontology::play_in_scenario(&sc, &step).await {
                                Ok(_) => {
                                    busy.set(false);
                                    toasts::success("scenario-played");
                                    if let Some(cb) = on_done {
                                        cb.call(());
                                    }
                                    on_close.call(());
                                    return;
                                }
                                Err(e) => Err(e),
                            }
                        }
                        None => {
                            api::ontology::invoke_action(&id, &key, &body, app.as_deref()).await
                        }
                    };
                    busy.set(false);
                    match res {
                        Ok(r) if r.written => done.set(Some(r)),
                        Ok(r) => {
                            toasts::success(
                                t!("onto-action-sent", count : r.flows.len()).to_string(),
                            );
                            if let Some(cb) = on_done {
                                cb.call(());
                            }
                            on_close.call(());
                        }
                        Err(e) => {
                            match crate::components::ontology::field_errors(&e) {
                                Some(fields) => errors.set(fields),
                                None => {
                                    match refusals_of(&e) {
                                        Some(r) => refused.set(r),
                                        None => toasts::error(e),
                                    }
                                }
                            }
                        }
                    }
                });
            },
            div { class: "space-y-3",
                p { class: "text-sm text-gray-600",
                    {
                        match (in_scenario, writes) {
                            (true, _) => t!("scenario-play-hint"),
                            (false, true) => t!("onto-action-hint-writes"),
                            (false, false) => t!("onto-action-hint"),
                        }
                    }
                }
                if !open.is_empty() {
                    div {
                        label {
                            class: "block text-xs font-medium text-gray-500 mb-1",
                            r#for: "action-scenario",
                            {t!("scenario-play-in")}
                        }
                        select {
                            id: "action-scenario",
                            class: crate::components::ui::INPUT,
                            "data-testid": "onto-action-scenario",
                            onchange: move |e| {
                                let v = e.value();
                                preview.set(None);
                                chosen_scenario.set((!v.is_empty()).then_some(v));
                            },
                            option { value: "", {t!("scenario-real-data")} }
                            for (id, name) in open.iter().cloned() {
                                option {
                                    key: "{id}",
                                    value: "{id}",
                                    selected: scenario.as_deref() == Some(id.as_str()),
                                    "{name}"
                                }
                            }
                        }
                    }
                }
                if action.confirm {
                    p { class: "text-sm text-amber-700", {t!("onto-action-confirm-hint")} }
                }
                for p in action.params.iter().filter(|p| !p.kind.is_temporal()).cloned() {
                    if let PropertyKind::Ref { to_type } = &p.kind {
                        {
                            rsx! {
                                RefSearch {
                                    key: "{p.key}",
                                    field: p.key.clone(),
                                    label: format!(
                                        "{}{}",
                                        super::property_input::prop_label(&p),
                                        if p.required { " *" } else { "" },
                                    ),
                                    to_type: to_type.clone(),
                                    doc,
                                    chosen: prefilled(&linked.read(), &doc.read(), &p.key),
                                    hint: prefilled(&linked.read(), &doc.read(), &p.key)
                                        .map(|_| t!("onto-ref-linked").to_string()),
                                    error: field_error(&errors.read(), &p.key),
                                }
                            }
                        }
                    } else {
                        {
                            rsx! {
                                PropertyInput {
                                    key: "{p.key}",
                                    error: field_error(&errors.read(), &p.key),
                                    def: p.clone(),
                                    doc,
                                }
                            }
                        }
                    }
                }
                if writes {
                    button {
                        class: BTN_GHOST,
                        r#type: "button",
                        disabled: busy(),
                        "data-testid": "onto-action-check",
                        onclick: move |_| {
                            let (id, key, body) = (check_id.clone(), check_key.clone(), doc.read().clone());
                            refused.set(Vec::new());
                            preview.set(None);
                            errors.set(Map::new());
                            busy.set(true);
                            spawn(async move {
                                let res = api::ontology::check_action(&id, &key, &body).await;
                                busy.set(false);
                                match res {
                                    Ok(c) if c.refused.is_empty() => preview.set(Some(c)),
                                    Ok(c) => refused.set(c.refused),
                                    Err(e) => {
                                        match crate::components::ontology::field_errors(&e) {
                                            Some(fields) => errors.set(fields),
                                            None => toasts::error(e),
                                        }
                                    }
                                }
                            });
                        },
                        {t!("onto-action-check")}
                    }
                }
                div { role: "status", class: "space-y-2",
                    for (i, r) in refused.read().iter().enumerate() {
                        p {
                            key: "{i}",
                            class: "text-sm text-red-600",
                            "data-testid": "onto-action-refused",
                            {super::tr(&r.message, &r.messages)}
                        }
                    }
                    if let Some(c) = preview() {
                        Plan { check: c }
                    }
                }
            }
        }
    }
}

/// What an action would do, one line each.
#[component]
fn Plan(check: ActionCheck) -> Element {
    let c = check;
    rsx! {
        ul {
            class: "list-disc pl-5 text-sm text-gray-700",
            "data-testid": "onto-action-preview",
            for (k, v) in c.set.iter() {
                li { key: "{k}",
                    if v.is_null() {
                        {t!("onto-action-preview-empty", property : k.clone())}
                    } else {
                        {t!("onto-action-preview-set", property : k.clone(), value : shown(v))}
                    }
                }
            }
            if !c.opens.is_empty() {
                li { {t!("onto-action-preview-opens", count : c.opens.len())} }
            }
            if !c.closes.is_empty() {
                li { {t!("onto-action-preview-closes", count : c.closes.len())} }
            }
            if !c.flows.is_empty() {
                li { {t!("onto-action-preview-flows", count : c.flows.len())} }
            }
        }
    }
}

/// The dry run of an action a machine asked for, as the reader would run it now.
#[component]
pub fn ActionPlan(object: String, action: String, params: Map<String, Value>) -> Element {
    let read = use_resource(use_reactive!(|(object, action, params)| async move {
        api::ontology::check_action(&object, &action, &params).await
    }));
    rsx! {
        section { class: "space-y-2",
            h3 { class: "text-sm font-semibold text-ink", {t!("proposals-action-plan")} }
            match &*read.read() {
                None => rsx! {
                    p { class: "text-sm text-slate", {t!("common-loading")} }
                },
                Some(Err(e)) => rsx! {
                    p { class: "text-sm text-alarm", role: "alert", {crate::api::error_i18n::localize(e)} }
                },
                Some(Ok(c)) => rsx! {
                    for (i, r) in c.refused.iter().enumerate() {
                        p { key: "{i}", class: "text-sm text-red-600", {super::tr(&r.message, &r.messages)} }
                    }
                    Plan { check: c.clone() }
                },
            }
        }
    }
}

/// What an action wrote is done: its undo, by its author, while nothing moved (D1439).
#[component]
fn ActionDone(title: String, run: ActionInvocation, on_close: Callback<()>) -> Element {
    let mut busy = use_signal(|| false);
    let id = run.invocation_id.to_string();
    rsx! {
        Modal { title, max_width: "max-w-md", on_close,
            div { class: "space-y-4", "data-testid": "onto-action-done",
                p { role: "status", class: "text-sm text-gray-700", {t!("onto-action-written")} }
                if run.flows_unreached {
                    p { class: "text-sm text-amber-700", {t!("onto-action-flows-unreached")} }
                } else if !run.flows.is_empty() {
                    p { class: "text-sm text-gray-600", {t!("onto-action-undo-flows")} }
                }
                div { class: MODAL_FOOTER,
                    button {
                        class: BTN_GHOST,
                        r#type: "button",
                        disabled: busy(),
                        "data-testid": "onto-action-undo",
                        onclick: move |_| {
                            let id = id.clone();
                            busy.set(true);
                            spawn(async move {
                                let res = api::ontology::undo_action(&id).await;
                                busy.set(false);
                                match res {
                                    Ok(_) => {
                                        toasts::success(t!("onto-action-undone").to_string());
                                        on_close.call(());
                                    }
                                    Err(e) => toasts::error(e),
                                }
                            });
                        },
                        {t!("onto-action-undo")}
                    }
                    button {
                        class: BTN_SECONDARY,
                        r#type: "button",
                        onclick: move |_| on_close.call(()),
                        {t!("common-close")}
                    }
                }
            }
        }
    }
}

/// The messages a 409 `ontology-action-refused` carries.
pub(super) fn refusals_of(e: &api::error::ApiError) -> Option<Vec<ActionRefusal>> {
    if e.code.as_deref() != Some(pnex_core::err_codes::ONTOLOGY_ACTION_REFUSED) {
        return None;
    }
    serde_json::from_value(e.args.as_ref()?.get("refused")?.clone()).ok()
}

fn shown(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// Title of `key` when its value is still the one taken from the links (an
/// assistant's proposal wins over them).
fn prefilled(
    linked: &std::collections::BTreeMap<String, (String, String)>,
    doc: &Map<String, Value>,
    key: &str,
) -> Option<String> {
    let (id, title) = linked.get(key)?;
    (doc.get(key).and_then(Value::as_str) == Some(id.as_str())).then(|| title.clone())
}

pub(super) fn field_error(errs: &Map<String, Value>, key: &str) -> Option<String> {
    errs.get(&format!("params.{key}"))
        .or_else(|| errs.get(key))
        .and_then(|v| v.as_str())
        .map(|t| crate::api::error_i18n::localize_field(key, t))
}

/// `ref` parameters with exactly one linked object of their type, open
/// links only: key -> (id, title). Two candidates leave the choice open.
fn prefill(
    object_id: &str,
    params: &[PropertyDef],
    links: &[LinkView],
) -> std::collections::BTreeMap<String, (String, String)> {
    let mut out = std::collections::BTreeMap::new();
    for p in params {
        let PropertyKind::Ref { to_type } = &p.kind else {
            continue;
        };
        let mut others: Vec<_> = links
            .iter()
            .filter(|l| l.valid_to.is_none())
            .map(|l| {
                if l.source.id == object_id {
                    &l.target
                } else {
                    &l.source
                }
            })
            .filter(|o| &o.type_key == to_type && o.id != object_id)
            .collect();
        others.sort_by(|a, b| a.id.cmp(&b.id));
        others.dedup_by(|a, b| a.id == b.id);
        if let [one] = others.as_slice() {
            out.insert(p.key.clone(), (one.id.clone(), one.title.clone()));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use pnex_core::ontology::api::ObjectRef;

    fn obj(id: &str, ty: &str) -> ObjectRef {
        ObjectRef {
            id: id.into(),
            type_key: ty.into(),
            title: format!("T{id}"),
            native_id: String::new(),
        }
    }

    fn link(from: ObjectRef, to: ObjectRef, closed: bool) -> LinkView {
        LinkView {
            revision: String::new(),
            id: 0,
            link_type: "l".into(),
            source: from,
            target: to,
            attributes: Map::new(),
            valid_from: String::new(),
            valid_to: closed.then(String::new),
            source_ref: None,
            history: None,
            composed: false,
        }
    }

    fn param(key: &str, to: &str) -> PropertyDef {
        serde_json::from_value(serde_json::json!({"key": key, "kind": "ref", "to_type": to}))
            .unwrap()
    }

    #[test]
    fn only_a_single_open_link_prefills() {
        let lead = obj("L", "lead");
        let params = [
            param("organization", "organization"),
            param("person", "person"),
        ];
        let links = [
            link(lead.clone(), obj("A", "organization"), false),
            link(obj("A", "organization"), lead.clone(), false),
            link(lead.clone(), obj("B", "organization"), true),
            link(obj("P", "person"), lead.clone(), false),
            link(lead.clone(), obj("Q", "person"), false),
        ];
        let got = prefill("L", &params, &links);
        assert_eq!(got.get("organization"), Some(&("A".into(), "TA".into())));
        assert!(!got.contains_key("person"), "two people: the human picks");
    }
}
