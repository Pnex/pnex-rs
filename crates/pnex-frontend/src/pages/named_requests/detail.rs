//! One named request in the side drawer of its collection: what it does, its versions, and
//! a try with values, on the connector picked (D1291).

use std::collections::BTreeMap;

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::named_query::{
    NamedQuery, NamedRequestCollection, NamedRequestResult, NamedRequestTest, NamedRequestView,
    QueryKind, QueryMode,
};
use pnex_core::resources::KIND_NAMED_REQUEST;

use super::editor::Editor;
use crate::api;
use crate::api::error_i18n::localize;
use crate::api::named_requests::CallFilter;
use crate::components::confirm::ConfirmDialog;
use crate::components::labels_editor::{LabelChips, LabelsButton};
use crate::components::named_request::{system, typed, ResultPanel, ValueField, Verb};
use crate::components::side_drawer::SideDrawer;
use crate::components::ui::{
    BTN_DANGER, BTN_GHOST, BTN_PRIMARY, BTN_SECONDARY_SM, FIELD_ERROR, FIELD_HELP, FIELD_LABEL,
    INPUT,
};
use crate::components::versions_drawer::{VersionRow, VersionsDrawer};
use crate::state::access::can;

/// The text of a version, for the drawer to compare.
fn text(q: &NamedQuery) -> String {
    serde_json::to_string_pretty(q).unwrap_or_default()
}

#[component]
pub(super) fn Detail(
    request: NamedRequestView,
    /// Connectors that serve its collection: where a try may go.
    connectors: Vec<String>,
    collections: Vec<NamedRequestCollection>,
    folders: Vec<String>,
    on_close: EventHandler<()>,
    on_calls: EventHandler<CallFilter>,
    /// Something changed; the id to show next when it is another one.
    on_changed: EventHandler<Option<String>>,
) -> Element {
    // What the editor opens on: the latest version, or an older one picked in the drawer.
    let mut editing = use_signal(|| None::<NamedQuery>);
    let mut removing = use_signal(|| false);
    let mut versions = use_signal(|| false);
    let own_id = request.version.map(|_| request.id.clone());
    let labels = crate::components::labels_editor::use_row_labels(KIND_NAMED_REQUEST, move || {
        own_id.clone().into_iter().collect()
    })
    .get(&request.id)
    .cloned()
    .unwrap_or_default();
    let q = request.query.clone();
    let own = request.version;
    let can_write = can("named-requests:write");
    let (id, for_copy, for_delete) = (request.id.clone(), request.id.clone(), request.id.clone());
    // D1421: a draft flow that exposes this request, opened in the editor.
    let expose = {
        let (id, version, q) = (request.id.clone(), request.version, q.clone());
        move |_| {
            let params = pnex_core::CreateFlow {
                key: None,
                name: t!("nr-expose-flow-name", name: q.name.clone()).to_string(),
                device_id: None,
                graph: pnex_core::flow_api::exposed_request(&id, version, &q),
                note: None,
            };
            spawn(async move {
                match api::flows::create(params).await {
                    Ok(flow) => {
                        navigator().push(crate::app::Route::Flows {
                            id: flow.id.to_string(),
                        });
                    }
                    Err(e) => crate::state::toasts::error(localize(&e)),
                }
            });
        }
    };
    let what = match q.kind {
        QueryKind::Sql => q.sql.clone(),
        QueryKind::Http => q
            .request
            .as_ref()
            .map(|r| r.path.clone())
            .unwrap_or_default(),
        QueryKind::Mongodb => (q.mongodb.as_ref())
            .map(|m| format!("{}\n{}", m.collection, m.pipeline))
            .unwrap_or_default(),
        QueryKind::Elasticsearch => (q.elasticsearch.as_ref())
            .map(|s| format!("{}\n{}", s.index, s.search))
            .unwrap_or_default(),
        QueryKind::Graphql => q
            .graphql
            .as_ref()
            .map(|g| g.query.clone())
            .unwrap_or_default(),
    };
    let mut subtitle = system(&q);
    if let Some(v) = own {
        subtitle.push_str(&format!(" · {}", t!("nr-version", n: v)));
    }
    if let Some(pack) = &request.pack {
        let from = if super::api_key(pack).is_some() {
            t!("nr-from-api")
        } else {
            t!("nr-from-pack", pack: pack.clone())
        };
        subtitle.push_str(&format!(" · {from}"));
    }
    rsx! {
        div { class: "contents", "data-testid": "nr-detail",
            SideDrawer {
                title: q.name.clone(),
                subtitle,
                on_close,
                footer: (own.is_some() || can_write || can("flows:write")).then(|| rsx! {
                    if can("flows:write") {
                        button {
                            class: BTN_SECONDARY_SM,
                            r#type: "button",
                            "data-testid": "nr-expose",
                            title: t!("nr-expose-help"),
                            onclick: expose.clone(),
                            {t!("nr-expose")}
                        }
                    }
                    if own.is_some() {
                        LabelsButton {
                            kind: KIND_NAMED_REQUEST.to_string(),
                            id: id.clone(),
                            can_write,
                            on_changed: move |_| on_changed.call(None),
                        }
                        button {
                            class: BTN_SECONDARY_SM,
                            r#type: "button",
                            onclick: move |_| versions.set(true),
                            {t!("nr-versions")}
                        }
                        if can_write {
                            button {
                                class: BTN_SECONDARY_SM,
                                r#type: "button",
                                onclick: {
                                    let q = q.clone();
                                    move |_| editing.set(Some(q.clone()))
                                },
                                {t!("db-edit")}
                            }
                        }
                        if can("named-requests:delete") {
                            button {
                                class: BTN_DANGER,
                                r#type: "button",
                                onclick: move |_| removing.set(true),
                                {t!("common-delete")}
                            }
                        }
                    } else if can_write {
                        button {
                            class: BTN_SECONDARY_SM,
                            r#type: "button",
                            title: t!("nr-copy-help"),
                            onclick: move |_| {
                                let id = for_copy.clone();
                                spawn(async move {
                                    match api::named_requests::copy(&id).await {
                                        Ok(mine) => on_changed.call(Some(mine.id)),
                                        Err(e) => crate::state::toasts::error(localize(&e)),
                                    }
                                });
                            },
                            {t!("nr-copy")}
                        }
                    }
                }),
                div { class: "space-y-3 p-4",
                    LabelChips { labels }
                    if !q.description.is_empty() {
                        p { class: "text-sm text-ink wrap-anywhere", "{q.description}" }
                    }
                    div { class: "flex items-start gap-2",
                        Verb { query: q.clone() }
                        pre { class: "max-h-48 min-w-0 flex-1 overflow-auto whitespace-pre-wrap font-mono text-xs leading-5 text-ink wrap-anywhere",
                            "{what}"
                        }
                    }
                    if q.mode == QueryMode::Write {
                        p { class: "text-sm text-warn-text", {t!("nr-writes")} }
                    }
                }
                if can("named-requests:run") {
                    // A new version starts its try afresh.
                    Try {
                        key: "{own:?}",
                        id: id.clone(),
                        query: q.clone(),
                        connectors,
                    }
                }
                if can("external-calls:read") {
                    div { class: "border-t border-line p-4",
                        button {
                            class: BTN_GHOST,
                            r#type: "button",
                            onclick: {
                                let id = id.clone();
                                move |_| {
                                    on_calls
                                        .call(CallFilter {
                                            request: id.clone(),
                                            ..Default::default()
                                        })
                                }
                            },
                            {t!("nr-calls-of-request")}
                        }
                    }
                }
            }
        }
        if let (Some(from), Some(version)) = (editing(), own) {
            Editor {
                initial: Some((id.clone(), version, from)),
                collection: q.collection.clone(),
                collections,
                folders,
                on_close: move |_| editing.set(None),
                on_saved: move |_| {
                    editing.set(None);
                    on_changed.call(None);
                },
            }
        }
        if let (true, Some(active)) = (versions(), own) {
            Versions {
                id: id.clone(),
                active,
                can_write,
                on_close: move |_| versions.set(false),
                on_open: move |q| {
                    versions.set(false);
                    if can_write {
                        editing.set(Some(q));
                    }
                },
            }
        }
        if removing() {
            ConfirmDialog {
                title: t!("nr-delete-title").to_string(),
                message: t!("nr-delete-message", name : q.name.clone()).to_string(),
                confirm_label: t!("common-delete").to_string(),
                on_cancel: move |_| removing.set(false),
                on_confirm: move |_| {
                    let id = for_delete.clone();
                    removing.set(false);
                    spawn(async move {
                        match api::named_requests::delete(&id).await {
                            Ok(()) => on_changed.call(Some(String::new())),
                            Err(e) => crate::state::toasts::error(localize(&e)),
                        }
                    });
                },
            }
        }
    }
}

#[component]
fn Versions(
    id: String,
    active: i32,
    can_write: bool,
    on_close: EventHandler<()>,
    on_open: EventHandler<NamedQuery>,
) -> Element {
    let approve = Some(("named_request", id.clone()));
    let list = use_resource(move || {
        let id = id.clone();
        async move { api::named_requests::versions(&id).await }
    });
    let rows = list.read().clone().map(|r| {
        r.map(|all| {
            all.iter()
                .map(|v| VersionRow {
                    version: v.version,
                    yaml: text(&v.definition),
                    created_at: v.created_at.clone(),
                    provenance: Some(v.provenance.clone()),
                    note: None,
                })
                .collect()
        })
    });
    rsx! {
        VersionsDrawer {
            rows,
            active_version: active,
            can_write,
            approve,
            on_close: move |_| on_close.call(()),
            on_open: move |row: VersionRow| {
                if let Ok(q) = serde_json::from_str(&row.yaml) {
                    on_open.call(q);
                }
            },
        }
    }
}

/// A try of the request as it is saved (D1166).
#[component]
fn Try(id: String, query: NamedQuery, connectors: Vec<String>) -> Element {
    let mut values = use_signal(BTreeMap::<String, String>::new);
    // The connector the request names comes first; another one serves the same system.
    let named = query.connector.clone();
    let mut on = use_signal(move || named);
    let mut choices = vec![query.connector.clone()];
    choices.extend(connectors.into_iter().filter(|c| *c != query.connector));
    let mut sure = use_signal(|| false);
    let mut busy = use_signal(|| false);
    let mut result = use_signal(|| None::<NamedRequestResult>);
    let mut error = use_signal(|| None::<String>);
    let sql = query.kind == QueryKind::Sql;
    let leaves = query.mode == QueryMode::Write && !sql;
    let params = query.params.clone();
    let missing = params.iter().any(|p| {
        !p.optional
            && p.default.is_none()
            && values
                .read()
                .get(&p.name)
                .is_none_or(|v| v.trim().is_empty())
    });
    let for_run = params.clone();
    let for_default = query.connector.clone();
    let run = use_callback(move |after: Option<String>| {
        let input = NamedRequestTest {
            version: None,
            params: for_run
                .iter()
                .filter_map(|p| {
                    let v = typed(p.kind, values.peek().get(&p.name)?)?;
                    Some((p.name.clone(), v))
                })
                .collect(),
            after,
            confirm: sure(),
            connector: Some(on()).filter(|c| !c.is_empty() && *c != for_default),
        };
        let id = id.clone();
        busy.set(true);
        error.set(None);
        spawn(async move {
            match api::named_requests::test(&id, &input).await {
                Ok(r) => result.set(Some(r)),
                Err(e) => {
                    result.set(None);
                    error.set(Some(localize(&e)));
                }
            }
            // One yes, one call.
            sure.set(false);
            busy.set(false);
        });
    });
    rsx! {
        div { class: "space-y-4 border-t border-line p-4",
            h3 { class: "text-base font-semibold text-ink", {t!("nr-try")} }
            if !query.on_tables() && choices.len() > 1 {
                div {
                    label { class: FIELD_LABEL, r#for: "nr-try-connector", {t!("nr-connector")} }
                    select {
                        id: "nr-try-connector",
                        class: INPUT,
                        onchange: move |e| on.set(e.value()),
                        for c in choices.iter() {
                            option {
                                key: "{c}",
                                value: "{c}",
                                selected: *c == on(),
                                "{c}"
                            }
                        }
                    }
                }
            }
            if !params.is_empty() {
                div { class: "grid gap-4 sm:grid-cols-2",
                    for p in params.iter().cloned() {
                        ValueField {
                            key: "{p.name}",
                            value: values.read().get(&p.name).cloned().unwrap_or_default(),
                            fixed_only: true,
                            on_change: {
                                let name = p.name.clone();
                                move |v: String| {
                                    values.with_mut(|all| all.insert(name.clone(), v));
                                }
                            },
                            param: p,
                        }
                    }
                }
            }
            if leaves {
                label { class: "flex items-center gap-2 text-sm text-ink",
                    input {
                        r#type: "checkbox",
                        checked: sure(),
                        onchange: move |e| sure.set(e.checked()),
                    }
                    {t!("nr-try-leaves")}
                }
            } else if query.mode == QueryMode::Write {
                p { class: FIELD_HELP, {t!("nr-try-undone")} }
            }
            button {
                class: BTN_PRIMARY,
                r#type: "button",
                "data-testid": "nr-run",
                disabled: busy() || missing || (leaves && !sure())
                    || (query.mode == QueryMode::Write && !can("named-requests:write")),
                onclick: move |_| run.call(None),
                if busy() {
                    {t!("nr-try-busy")}
                } else {
                    {t!("nr-try-run")}
                }
            }
            if let Some(e) = error() {
                p { class: FIELD_ERROR, role: "alert", "{e}" }
            }
            if let Some(r) = result() {
                ResultPanel {
                    result: r,
                    busy: busy(),
                    on_more: move |next: String| run.call(Some(next)),
                }
            }
        }
    }
}
