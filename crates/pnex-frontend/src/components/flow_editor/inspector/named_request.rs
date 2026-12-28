use super::helpers::*;
use super::*;
use crate::components::named_request::{
    raw, set_kind, set_tables, system, typed, violation_text, RequestFields, TargetFields,
    ValueField, Verb,
};
use crate::components::ui::{BTN_SECONDARY_SM, FIELD_HELP, FIELD_LABEL, INPUT};
use pnex_core::connectors::ConnectorKind;
use pnex_core::named_query::node::{InlineRequest, NamedRequestConfig, OnError, SavedRequest};
use pnex_core::named_query::{
    NamedParam, NamedQuery, NamedRequestCollection, NamedRequestView, QueryKind,
};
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

/// Form of the `named_request` node (connectors.md D1165, D1237): a saved request picked in
/// the same tree as the page, or one written here, then the values each message gives.
#[component]
pub(super) fn NamedRequestForm(
    mut cx: EditorCx,
    initial: NamedRequestConfig,
    can_write: bool,
) -> Element {
    let saved_id = initial
        .saved
        .as_ref()
        .map(|s| s.id.clone())
        .unwrap_or_default();
    let wanted = use_signal(|| saved_id.clone());
    if *wanted.peek() != saved_id {
        let mut wanted = wanted;
        wanted.set(saved_id.clone());
    }
    let found = use_resource(move || async move {
        let id = wanted();
        if id.is_empty() {
            return None;
        }
        Some(api::named_requests::get(&id).await.ok())
    });
    let written = initial.inline.is_some();
    let picked: Option<NamedRequestView> = found.read().clone().flatten().flatten();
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
    let gone = matches!(&*found.read(), Some(Some(None)));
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
                Saved {
                    cx,
                    saved: initial.saved.clone().unwrap_or_default(),
                    picked: picked.clone(),
                    gone,
                    newer,
                    can_write,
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
            .filter(|c| {
                !matches!(
                    c.kind,
                    ConnectorKind::Webhook
                        | ConnectorKind::Git
                        | ConnectorKind::S3
                        | ConnectorKind::Syslog
                )
            })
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

/// What the picker lists: the collections, the requests of one, or what a search found.
#[derive(Clone, PartialEq)]
enum Row {
    Collection(NamedRequestCollection),
    Request(Box<NamedRequestView>),
}

/// Requests a search shows at most: more words narrow it.
const FOUND_MAX: i64 = 30;

/// The saved request of the node (connectors.md D1290, D1291): searched in the box, no
/// dialog, then the instance it goes to.
#[component]
fn Saved(
    mut cx: EditorCx,
    saved: SavedRequest,
    picked: Option<NamedRequestView>,
    gone: bool,
    newer: Option<i32>,
    can_write: bool,
) -> Element {
    let mut choosing = use_signal(|| saved.id.is_empty());
    let mut search = use_signal(String::new);
    let mut inside = use_signal(|| None::<NamedRequestCollection>);
    let mut cursor = use_signal(|| 0usize);
    let collections =
        use_resource(|| async { api::named_requests::collections().await.unwrap_or_default() });
    let found = use_resource(move || {
        let (term, within) = (search(), inside());
        async move {
            match (term.trim().is_empty(), within) {
                (true, None) => Vec::new(),
                (true, Some(c)) => api::named_requests::list(&c.id, "", "")
                    .await
                    .unwrap_or_default(),
                (false, _) => api::named_requests::search(&term, FOUND_MAX)
                    .await
                    .map(|p| p.results)
                    .unwrap_or_default(),
            }
        }
    });
    let all = collections.read().clone().unwrap_or_default();
    let name_of = |id: &str| {
        all.iter()
            .find(|c| c.id == id)
            .map(|c| crate::components::ontology::tr(&c.name, &c.names))
            .unwrap_or_default()
    };
    let rows: Vec<Row> = if search.read().trim().is_empty() && inside.read().is_none() {
        all.iter()
            .filter(|c| c.requests > 0)
            .cloned()
            .map(Row::Collection)
            .collect()
    } else {
        found
            .read()
            .clone()
            .unwrap_or_default()
            .into_iter()
            .map(|r| Row::Request(Box::new(r)))
            .collect()
    };
    let at = cursor().min(rows.len().saturating_sub(1));
    let mut choose = move |row: Row| match row {
        Row::Collection(c) => {
            inside.set(Some(c));
            cursor.set(0);
        }
        Row::Request(r) => {
            if !can_write {
                return;
            }
            let (id, version, tables) = (r.id.clone(), r.version, r.query.on_tables());
            patch(&mut cx, move |c| {
                c.saved = Some(SavedRequest {
                    id,
                    version,
                    ..Default::default()
                });
                if tables {
                    c.after = None;
                }
            });
            choosing.set(false);
            search.set(String::new());
        }
    };
    let for_keys = rows.clone();
    if !choosing() {
        if let Some(r) = picked.clone() {
            let place = [
                name_of(&r.query.collection),
                system(&r.query),
                r.query.folder.clone(),
            ]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
            let served = all
                .iter()
                .find(|c| c.id == r.query.collection)
                .map(|c| c.connectors.clone())
                .unwrap_or_default();
            return rsx! {
                div { class: "space-y-3",
                    div { class: "flex items-start gap-2 rounded-lg border border-line p-3",
                        Verb { query: r.query.clone() }
                        div { class: "min-w-0 flex-1",
                            p { class: "text-sm font-medium text-ink wrap-anywhere",
                                "{r.query.name}"
                            }
                            p { class: "text-xs text-slate wrap-anywhere", "{place}" }
                        }
                        if can_write {
                            button {
                                class: BTN_SECONDARY_SM,
                                r#type: "button",
                                onclick: move |_| choosing.set(true),
                                {t!("nr-node-change")}
                            }
                        }
                    }
                    Newer { cx, newer, can_write }
                    if !r.query.on_tables() {
                        Instance {
                            cx,
                            saved: saved.clone(),
                            request: r.clone(),
                            served,
                            can_write,
                        }
                    }
                }
            };
        }
    }
    let on_key = move |e: KeyboardEvent| match e.key() {
        Key::Named(NamedKey::ArrowDown) => {
            e.prevent_default();
            cursor.set((at + 1).min(for_keys.len().saturating_sub(1)));
        }
        Key::Named(NamedKey::ArrowUp) => {
            e.prevent_default();
            cursor.set(at.saturating_sub(1));
        }
        Key::Named(NamedKey::Enter) => {
            e.prevent_default();
            if let Some(row) = for_keys.get(at).cloned() {
                choose(row);
            }
        }
        Key::Named(NamedKey::Escape) if inside.read().is_some() => inside.set(None),
        _ => {}
    };
    // Each row as it reads: a name, a note (count or place), and its verb for a request.
    let lines: Vec<(Row, String, String, Option<NamedQuery>)> = rows
        .iter()
        .map(|row| match row {
            Row::Collection(c) => (
                row.clone(),
                crate::components::ontology::tr(&c.name, &c.names),
                c.requests.to_string(),
                None,
            ),
            Row::Request(r) => {
                let place = [name_of(&r.query.collection), r.query.folder.clone()]
                    .into_iter()
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(" · ");
                (
                    row.clone(),
                    r.query.name.clone(),
                    place,
                    Some(r.query.clone()),
                )
            }
        })
        .collect();
    let back = inside()
        .filter(|_| search.read().trim().is_empty())
        .map(|c| crate::components::ontology::tr(&c.name, &c.names));
    rsx! {
        div { class: "space-y-2",
            input {
                class: INPUT,
                r#type: "search",
                role: "combobox",
                aria_expanded: "true",
                aria_controls: "nr-node-list",
                aria_activedescendant: "nr-node-row-{at}",
                placeholder: t!("nr-node-search"),
                aria_label: t!("nr-node-search"),
                disabled: !can_write,
                value: "{search}",
                oninput: move |e| {
                    search.set(e.value());
                    cursor.set(0);
                },
                onkeydown: on_key,
            }
            if let Some(name) = back {
                button {
                    class: "text-sm text-signal hover:underline",
                    r#type: "button",
                    onclick: move |_| inside.set(None),
                    {t!("nr-node-back", name : name)}
                }
            }
            ul {
                id: "nr-node-list",
                role: "listbox",
                class: "max-h-64 overflow-y-auto rounded-lg border border-line p-1",
                if rows.is_empty() {
                    li { class: "p-3 text-sm text-slate", {t!("nr-node-none")} }
                }
                for (i, (row, name, note, query)) in lines.into_iter().enumerate() {
                    li {
                        key: "{i}",
                        id: "nr-node-row-{i}",
                        role: "option",
                        aria_selected: i == at,
                        class: if i == at { "rounded-md bg-signal-soft" } else { "rounded-md" },
                        button {
                            class: "flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left hover:bg-gray-50",
                            r#type: "button",
                            tabindex: "-1",
                            onclick: move |_| choose(row.clone()),
                            if let Some(query) = query {
                                Verb { query }
                            }
                            span { class: "min-w-0 flex-1 truncate text-sm text-ink",
                                "{name}"
                            }
                            span { class: "max-w-[45%] shrink-0 truncate text-xs text-slate",
                                "{note}"
                            }
                        }
                    }
                }
            }
            if gone {
                p { class: FIELD_HELP, {t!("nr-node-gone")} }
            }
            if picked.is_some() {
                button {
                    class: "text-sm text-slate hover:text-ink",
                    r#type: "button",
                    onclick: move |_| choosing.set(false),
                    {t!("common-cancel")}
                }
            }
        }
    }
}

/// A newer version of the saved request, for a person to take (D1163).
#[component]
fn Newer(mut cx: EditorCx, newer: Option<i32>, can_write: bool) -> Element {
    let Some(v) = newer else {
        return rsx! {};
    };
    rsx! {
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

/// Stands for an address of its own in the list of instances.
const OWN: &str = " own";

/// The instance a saved request goes to: the connector it names, another that serves its
/// collection, or an address of its own for this node only (D1291).
#[component]
fn Instance(
    mut cx: EditorCx,
    saved: SavedRequest,
    request: NamedRequestView,
    served: Vec<String>,
    can_write: bool,
) -> Element {
    let named = request.query.connector.clone();
    let mut choices = vec![named.clone()];
    choices.extend(served.into_iter().filter(|c| *c != named));
    let on = match (&saved.target, &saved.connector) {
        (Some(_), _) => OWN.to_string(),
        (None, Some(c)) => c.clone(),
        (None, None) => named.clone(),
    };
    if !choices.contains(&on) && on != OWN {
        choices.push(on.clone());
    }
    let http = request.query.kind != QueryKind::Sql;
    rsx! {
        div {
            label { class: FIELD_LABEL, r#for: "nr-node-instance", {t!("nr-connector")} }
            select {
                id: "nr-node-instance",
                class: INPUT,
                disabled: !can_write,
                onchange: move |e| {
                    let (v, named) = (e.value(), named.clone());
                    patch(
                        &mut cx,
                        move |c| {
                            let Some(s) = &mut c.saved else { return };
                            s.target = (v == OWN).then(Default::default);
                            s.connector = Some(v).filter(|v| *v != named && v != OWN);
                        },
                    );
                },
                for c in choices.iter() {
                    option { key: "{c}", value: "{c}", selected: *c == on, "{c}" }
                }
                if http {
                    option { value: OWN, selected: on == OWN, {t!("nr-node-other-address")} }
                }
            }
            p { class: FIELD_HELP, {t!("nr-node-instance-help")} }
        }
        if let Some(target) = saved.target.clone() {
            TargetFields {
                target,
                can_write,
                on_change: move |next| {
                    patch(
                        &mut cx,
                        move |c| {
                            if let Some(s) = &mut c.saved {
                                s.target = Some(next);
                            }
                        },
                    )
                },
            }
        }
    }
}
