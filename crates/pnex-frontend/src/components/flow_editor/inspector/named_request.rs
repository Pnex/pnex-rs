use super::helpers::*;
use super::*;
use crate::components::named_request::{
    raw, set_kind, set_tables, typed, violation_text, RequestFields, RequestTree, TargetFields,
    ValueField,
};
use crate::components::ui::{BTN_SECONDARY_SM, FIELD_HELP, FIELD_LABEL, INPUT};
use pnex_core::connectors::ConnectorKind;
use pnex_core::named_query::node::{InlineRequest, NamedRequestConfig, OnError, SavedRequest};
use pnex_core::named_query::{NamedParam, NamedQuery, QueryKind};
use pnex_core::ontology::flow::QueryOutput;

fn patch(cx: &mut EditorCx, f: impl FnOnce(&mut NamedRequestConfig) + 'static) {
    patch_selected(cx, move |node: &mut FlowNode| {
        if let FlowNodeKind::NamedRequest { config } = &mut node.kind {
            f(config);
        }
    });
}

/// Stands for the Tables in the list of systems: no connector may have this name.
const TABLES: &str = " tables";

/// A request written here starts as a plain read at an address of its own.
fn blank() -> InlineRequest {
    let mut definition = NamedQuery::default();
    set_kind(&mut definition, QueryKind::Http);
    InlineRequest {
        target: Some(Default::default()),
        definition,
    }
}

/// Form of the `named_request` node (pipelines.md D1165, D1237): a saved request picked in
/// the same tree as the page, or one written here, then the values each message gives.
#[component]
pub(super) fn NamedRequestForm(
    mut cx: EditorCx,
    initial: NamedRequestConfig,
    can_write: bool,
) -> Element {
    let mut search = use_signal(String::new);
    let list =
        use_resource(|| async { api::named_requests::list("", "").await.unwrap_or_default() });
    let all = list.read().clone().unwrap_or_default();
    let written = initial.inline.is_some();
    let saved_id = initial
        .saved
        .as_ref()
        .map(|s| s.id.clone())
        .unwrap_or_default();
    let picked = all.iter().find(|r| r.id == saved_id).cloned();
    let pinned = initial.saved.as_ref().and_then(|s| s.version);
    // A newer version waits for a person to take it (D1163).
    let newer = picked
        .as_ref()
        .and_then(|r| r.version)
        .filter(|v| pinned.is_some_and(|p| p < *v));
    let params: Vec<NamedParam> = match (&initial.inline, &picked) {
        (Some(i), _) => i.definition.params.clone(),
        (None, Some(r)) => r.query.params.clone(),
        _ => Vec::new(),
    };
    let tables = match (&initial.inline, &picked) {
        (Some(i), _) => i.target.is_none() && i.definition.on_tables(),
        (None, picked) => picked.as_ref().is_some_and(|r| r.query.on_tables()),
    };
    let term = search.read().trim().to_lowercase();
    let shown: Vec<_> = all
        .iter()
        .filter(|r| r.query.name.to_lowercase().contains(&term))
        .cloned()
        .collect();
    let open = !term.is_empty() || shown.len() < 12;
    let versions = all.clone();
    rsx! {
        div { class: "space-y-4",
            fieldset { class: "space-y-1.5",
                legend { class: FIELD_LABEL, {t!("nr-node-source")} }
                label { class: "flex items-center gap-2 text-sm text-ink",
                    input {
                        r#type: "radio",
                        name: "nr-source",
                        disabled: !can_write,
                        checked: !written,
                        onchange: move |_| patch(&mut cx, |c| c.inline = None),
                    }
                    {t!("nr-node-saved")}
                }
                label { class: "flex items-center gap-2 text-sm text-ink",
                    input {
                        r#type: "radio",
                        name: "nr-source",
                        disabled: !can_write,
                        checked: written,
                        onchange: move |_| {
                            patch(
                                &mut cx,
                                |c| {
                                    c.saved = None;
                                    c.inline = Some(Box::new(blank()));
                                },
                            )
                        },
                    }
                    {t!("nr-node-written")}
                }
            }
            if let Some(inline) = initial.inline.clone() {
                Written { cx, inline: *inline, can_write }
            } else {
                div { class: "space-y-2",
                    input {
                        class: INPUT,
                        r#type: "search",
                        placeholder: t!("common-search-name"),
                        aria_label: t!("common-search-name"),
                        value: "{search}",
                        oninput: move |e| search.set(e.value()),
                    }
                    div { class: "max-h-64 overflow-y-auto rounded-lg border border-line p-1",
                        if shown.is_empty() {
                            p { class: "p-3 text-sm text-slate", {t!("nr-node-none")} }
                        }
                        // A search opens every folder: a new tree.
                        {
                            rsx! {
                                RequestTree {
                                    key: "{open}",
                                    requests: shown,
                                    selected: saved_id.clone(),
                                    open,
                                    on_pick: move |id: String| {
                                        if !can_write {
                                            return;
                                        }
                                        let found = versions.iter().find(|r| r.id == id);
                                        let version = found.and_then(|r| r.version);
                                        let tables = found.is_some_and(|r| r.query.on_tables());
                                        patch(
                                            &mut cx,
                                            move |c| {
                                                c.saved = Some(SavedRequest { id, version });
                                                if tables {
                                                    c.after = None;
                                                }
                                            },
                                        );
                                    },
                                }
                            }
                        }
                    }
                    if list.read().is_some() && picked.is_none() && !saved_id.is_empty() {
                        p { class: FIELD_HELP, {t!("nr-node-gone")} }
                    }
                    if let Some(v) = newer {
                        div { class: "flex flex-wrap items-center gap-2 text-sm text-ink",
                            {t!("nr-node-newer", n : v)}
                            if can_write {
                                button {
                                    class: BTN_SECONDARY_SM,
                                    r#type: "button",
                                    onclick: move |_| {
                                        patch(
                                            &mut cx,
                                            move |c| {
                                                if let Some(s) = &mut c.saved {
                                                    s.version = Some(v);
                                                }
                                            },
                                        )
                                    },
                                    {t!("nr-node-take")}
                                }
                            }
                        }
                    }
                }
            }
            if !params.is_empty() {
                div { class: "space-y-3",
                    p { class: FIELD_LABEL, {t!("nr-node-values")} }
                    p { class: "text-xs text-slate", {t!("nr-node-values-help")} }
                    for p in params {
                        Given {
                            key: "{p.name}",
                            cx,
                            value: initial.params.get(&p.name).map(raw).unwrap_or_default(),
                            param: p,
                            can_write,
                        }
                    }
                }
            }
            NodeOutput {
                cx,
                initial: initial.clone(),
                tables,
                can_write,
            }
        }
    }
}

/// The value one parameter takes from the message. The text stays as typed.
#[component]
fn Given(mut cx: EditorCx, param: NamedParam, value: String, can_write: bool) -> Element {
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

#[component]
fn Written(mut cx: EditorCx, inline: InlineRequest, can_write: bool) -> Element {
    // Whoever may not read the connectors still writes an address of their own.
    let connectors = use_resource(|| async {
        let all = api::pipelines::connectors().await.unwrap_or_default();
        all.into_iter()
            .filter(|c| c.kind != ConnectorKind::Webhook)
            .collect::<Vec<_>>()
    });
    let known = connectors.read().clone().unwrap_or_default();
    let name = inline.definition.connector.clone();
    let kinds = match known.iter().find(|c| c.name == name).map(|c| c.kind) {
        Some(ConnectorKind::Postgres | ConnectorKind::Mysql) => vec![QueryKind::Sql],
        _ if inline.definition.kind == QueryKind::Sql => vec![QueryKind::Sql],
        _ => vec![QueryKind::Http, QueryKind::Graphql],
    };
    let wrong = inline.violations();
    let tables = inline.target.is_none() && inline.definition.on_tables();
    rsx! {
        div {
            label { class: FIELD_LABEL, r#for: "nr-node-connector", {t!("nr-node-system")} }
            select {
                id: "nr-node-connector",
                class: INPUT,
                disabled: !can_write,
                onchange: move |e| {
                    let name = e.value();
                    let picked = connectors
                        .peek()
                        .iter()
                        .flatten()
                        .find(|c| c.name == name)
                        .map(|c| c.kind);
                    patch(
                        &mut cx,
                        move |c| {
                            let Some(i) = &mut c.inline else { return };
                            if name == TABLES {
                                i.target = None;
                                c.after = None;
                                return set_tables(&mut i.definition);
                            }
                            i.target = name.is_empty().then(Default::default);
                            i.definition.connector = name;
                            let sql = matches!(
                                picked,
                                Some(ConnectorKind::Postgres | ConnectorKind::Mysql)
                            );
                            if sql {
                                set_kind(&mut i.definition, QueryKind::Sql);
                            } else if i.definition.kind == QueryKind::Sql {
                                set_kind(&mut i.definition, QueryKind::Http);
                            }
                        },
                    );
                },
                option { value: "", selected: inline.target.is_some(), {t!("nr-node-own-address")} }
                option { value: TABLES, selected: tables, {t!("nr-tables")} }
                if !name.is_empty() && !known.iter().any(|c| c.name == name) {
                    option { value: "{name}", selected: true, "{name}" }
                }
                for c in known.iter() {
                    option {
                        key: "{c.id}",
                        value: "{c.name}",
                        selected: c.name == name,
                        "{c.name}"
                    }
                }
            }
        }
        if let Some(target) = inline.target.clone() {
            TargetFields {
                target,
                can_write,
                on_change: move |next| {
                    patch(
                        &mut cx,
                        move |c| {
                            if let Some(i) = &mut c.inline {
                                i.target = Some(next);
                            }
                        },
                    )
                },
            }
        }
        RequestFields {
            query: inline.definition.clone(),
            kinds,
            can_write,
            on_change: move |next| {
                patch(
                    &mut cx,
                    move |c| {
                        if let Some(i) = &mut c.inline {
                            i.definition = next;
                        }
                    },
                )
            },
        }
        if let Some(first) = wrong.first() {
            p { class: "text-sm text-slate", role: "status", {violation_text(first)} }
        }
    }
}

/// What leaves the node, and what it does when the call fails. A question on the
/// `tables` never goes on.
#[component]
fn NodeOutput(
    mut cx: EditorCx,
    initial: NamedRequestConfig,
    tables: bool,
    can_write: bool,
) -> Element {
    let mut after = use_signal(|| initial.after.clone().unwrap_or_default());
    rsx! {
        div {
            label { class: FIELD_LABEL, r#for: "nr-output", {t!("nr-node-output")} }
            select {
                id: "nr-output",
                class: INPUT,
                disabled: !can_write,
                onchange: move |e| {
                    let to = if e.value() == "array" {
                        QueryOutput::Array
                    } else {
                        QueryOutput::Each
                    };
                    patch(&mut cx, move |c| c.output = to);
                },
                option {
                    value: "each",
                    selected: initial.output == QueryOutput::Each,
                    {t!("nr-node-output-each")}
                }
                option {
                    value: "array",
                    selected: initial.output == QueryOutput::Array,
                    {t!("nr-node-output-array")}
                }
            }
        }
        if !tables {
            div {
                label { class: FIELD_LABEL, r#for: "nr-after", {t!("nr-node-after")} }
                input {
                    id: "nr-after",
                    class: "{INPUT} font-mono",
                    placeholder: "$msg.next",
                    disabled: !can_write,
                    value: "{after}",
                    oninput: move |e| {
                        let v = e.value().trim().to_string();
                        after.set(e.value());
                        patch(&mut cx, move |c| c.after = Some(v).filter(|v| !v.is_empty()));
                    },
                }
                p { class: FIELD_HELP, {t!("nr-node-after-help")} }
            }
        }
        div {
            label { class: FIELD_LABEL, r#for: "nr-on-error", {t!("nr-node-on-error")} }
            select {
                id: "nr-on-error",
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
