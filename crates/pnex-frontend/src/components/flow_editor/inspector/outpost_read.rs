use super::helpers::*;
use super::*;
use crate::components::named_request::{raw, typed, ValueField};
use crate::components::ui::{FIELD_HELP, FIELD_LABEL, INPUT};
use pnex_core::named_query::node::OnError;
use pnex_core::outpost_read::OutpostReadConfig;
use pnex_core::outposts::{OutpostRead, OutpostView};

/// One per environment: more than an organization declares.
const OUTPOSTS_MAX: i64 = 200;

fn patch(cx: &mut EditorCx, f: impl FnOnce(&mut OutpostReadConfig) + 'static) {
    patch_selected(cx, move |node: &mut FlowNode| {
        if let FlowNodeKind::OutpostRead { config } = &mut node.kind {
            f(config);
        }
    });
}

/// Form of the `outpost_read` node (it-operations.md D1500): the outpost, one of the reads
/// it announces, the values and the case each message gives.
#[component]
pub(super) fn OutpostReadForm(
    mut cx: EditorCx,
    initial: OutpostReadConfig,
    can_write: bool,
) -> Element {
    let outposts = use_resource(|| async {
        api::outposts::list(OUTPOSTS_MAX, 0)
            .await
            .map(|p| p.results)
            .unwrap_or_default()
    });
    let known: Vec<OutpostView> = outposts.read().clone().unwrap_or_default();
    let reads: Vec<OutpostRead> = known
        .iter()
        .find(|o| o.environment == initial.outpost)
        .map(|o| o.reads.clone())
        .unwrap_or_default();
    let picked = reads
        .iter()
        .find(|r| r.name == initial.read && r.version == initial.version)
        .cloned();
    let chosen = if initial.read.is_empty() {
        String::new()
    } else {
        format!("{}@{}", initial.read, initial.version)
    };
    let chosen_known = picked.is_some() || chosen.is_empty();
    rsx! {
        div { class: "space-y-4",
            p { class: "text-xs text-slate", {t!("flows-outpost-read-help")} }
            div {
                label { class: FIELD_LABEL, r#for: "outpost-read-outpost",
                    {t!("flows-outpost-read-outpost")}
                }
                select {
                    id: "outpost-read-outpost",
                    class: INPUT,
                    disabled: !can_write,
                    onchange: move |e| {
                        let v = e.value();
                        patch(
                            &mut cx,
                            move |c| {
                                c.outpost = v;
                                c.read = String::new();
                                c.version = 0;
                            },
                        );
                    },
                    option { value: "", selected: initial.outpost.is_empty(),
                        {t!("flows-outpost-read-pick")}
                    }
                    if !initial.outpost.is_empty()
                        && !known.iter().any(|o| o.environment == initial.outpost)
                    {
                        option { value: "{initial.outpost}", selected: true, "{initial.outpost}" }
                    }
                    for o in known.iter() {
                        option {
                            key: "{o.id}",
                            value: "{o.environment}",
                            selected: o.environment == initial.outpost,
                            "{o.environment}"
                        }
                    }
                }
            }
            div {
                label { class: FIELD_LABEL, r#for: "outpost-read-read",
                    {t!("flows-outpost-read-read")}
                }
                select {
                    id: "outpost-read-read",
                    class: INPUT,
                    disabled: !can_write || initial.outpost.is_empty(),
                    onchange: move |e| {
                        let v = e.value();
                        let (name, version) = v.split_once('@').unwrap_or_default();
                        let (name, version) = (name.to_string(), version.parse().unwrap_or(0));
                        patch(
                            &mut cx,
                            move |c| {
                                c.read = name;
                                c.version = version;
                                c.params.clear();
                            },
                        );
                    },
                    option { value: "", selected: chosen.is_empty(), {t!("flows-outpost-read-pick")} }
                    if !chosen_known {
                        option { value: "{chosen}", selected: true, "{initial.read} v{initial.version}" }
                    }
                    for r in reads.iter() {
                        option {
                            key: "{r.name}@{r.version}",
                            value: "{r.name}@{r.version}",
                            selected: picked.as_ref() == Some(r),
                            "{r.name} v{r.version}"
                        }
                    }
                }
                if picked.as_ref().is_some_and(|r| r.approval) {
                    p { class: FIELD_HELP, {t!("flows-outpost-read-approval")} }
                }
                if picked.as_ref().is_some_and(|r| !r.rows_open) {
                    p { class: FIELD_HELP, {t!("flows-outpost-read-rows-closed")} }
                }
            }
            if let Some(read) = picked.filter(|r| !r.params.is_empty()) {
                div { class: "space-y-3",
                    p { class: FIELD_LABEL, {t!("nr-node-values")} }
                    p { class: "text-xs text-slate", {t!("nr-node-values-help")} }
                    for p in read.params {
                        Given {
                            key: "{read.name}-{p.name}",
                            cx,
                            value: initial.params.get(&p.name).map(raw).unwrap_or_default(),
                            param: p,
                            can_write,
                        }
                    }
                }
            }
            CaseFields { cx, initial: initial.clone(), can_write }
        }
    }
}

/// The value one parameter takes from the message. The text stays as typed.
#[component]
fn Given(
    mut cx: EditorCx,
    param: pnex_core::named_query::NamedParam,
    value: String,
    can_write: bool,
) -> Element {
    let mut text = use_signal(|| value.clone());
    let (name, kind) = (param.name.clone(), param.kind);
    rsx! {
        ValueField {
            param,
            value: text(),
            fixed_only: false,
            disabled: !can_write,
            on_change: move |v: String| {
                let (name, given) = (name.clone(), typed(kind, &v));
                text.set(v);
                patch(
                    &mut cx,
                    move |c| {
                        match given {
                            Some(v) => c.params.insert(name, v),
                            None => c.params.remove(&name),
                        };
                    },
                );
            },
        }
    }
}

/// The case of the read, and what the node does without an answer.
#[component]
fn CaseFields(mut cx: EditorCx, initial: OutpostReadConfig, can_write: bool) -> Element {
    let mut key = use_signal(|| initial.case_key.clone());
    let mut title = use_signal(|| initial.case_title.clone());
    rsx! {
        div {
            label { class: FIELD_LABEL, r#for: "outpost-read-key",
                {t!("flows-outpost-read-case-key")}
            }
            input {
                id: "outpost-read-key",
                class: "{INPUT} font-mono",
                placeholder: "$msg.payload.id",
                aria_describedby: "outpost-read-key-help",
                disabled: !can_write,
                value: "{key}",
                oninput: move |e| {
                    let v = e.value().trim().to_string();
                    key.set(e.value());
                    patch(&mut cx, move |c| c.case_key = v);
                },
            }
            p { id: "outpost-read-key-help", class: FIELD_HELP,
                {t!("flows-outpost-read-case-key-help")}
            }
        }
        div {
            label { class: FIELD_LABEL, r#for: "outpost-read-title",
                {t!("flows-outpost-read-case-title")}
            }
            input {
                id: "outpost-read-title",
                class: "{INPUT} font-mono",
                placeholder: "$msg.payload.title",
                disabled: !can_write,
                value: "{title}",
                oninput: move |e| {
                    let v = e.value().trim().to_string();
                    title.set(e.value());
                    patch(&mut cx, move |c| c.case_title = v);
                },
            }
        }
        div {
            label { class: FIELD_LABEL, r#for: "outpost-read-on-error",
                {t!("flows-outpost-read-on-error")}
            }
            select {
                id: "outpost-read-on-error",
                class: INPUT,
                disabled: !can_write,
                onchange: move |e| {
                    let to = if e.value() == "passthrough" {
                        OnError::Passthrough
                    } else {
                        OnError::Reject
                    };
                    patch(&mut cx, move |c| c.on_error = to);
                },
                option {
                    value: "reject",
                    selected: initial.on_error == OnError::Reject,
                    {t!("nr-node-on-error-reject")}
                }
                option {
                    value: "passthrough",
                    selected: initial.on_error == OnError::Passthrough,
                    {t!("nr-node-on-error-passthrough")}
                }
            }
        }
    }
}
