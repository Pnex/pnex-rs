//! Writing a named request: each save of the definition is a new version.

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::connectors::{Connector, ConnectorKind};
use pnex_core::named_query::{NamedQuery, NamedRequestCollection, QueryKind};

use crate::api;
use crate::api::error_i18n::localize;
use crate::components::crud::form::FormDialog;
use crate::components::named_request::{set_kind, set_tables, violation_text, RequestFields};
use crate::components::ui::{FIELD_ERROR, FIELD_HELP, FIELD_LABEL, INPUT};

#[component]
pub(super) fn Editor(
    /// Id, version and definition read; `None` creates.
    initial: Option<(String, i32, NamedQuery)>,
    /// The collections of the org it may go to; a new one starts in `collection`.
    collections: Vec<NamedRequestCollection>,
    collection: String,
    folders: Vec<String>,
    on_close: EventHandler<()>,
    on_saved: EventHandler<String>,
) -> Element {
    let start = initial.clone();
    let mut query = use_signal(move || {
        start.map(|s| s.2).unwrap_or(NamedQuery {
            collection,
            ..Default::default()
        })
    });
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
            .collect::<Vec<Connector>>()
    });
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let q = query();
    let list = connectors.read().clone();
    let known = list.clone().unwrap_or_default();
    let kinds = kinds_of(&known, &q);
    let wrong = q.saved_violations();
    let editing = initial.is_some();
    let submit = move |_| {
        let known = initial.clone();
        let body = query.peek().clone();
        busy.set(true);
        error.set(None);
        spawn(async move {
            let known = known
                .as_ref()
                .map(|(id, version, _)| (id.as_str(), *version));
            match api::named_requests::save(known, &body).await {
                Ok(saved) => on_saved.call(saved.id),
                Err(e) => error.set(Some(localize(&e))),
            }
            busy.set(false);
        });
    };
    rsx! {
        FormDialog {
            title: if editing { t!("nr-edit").to_string() } else { t!("nr-add").to_string() },
            submit_label:
            if editing {
                t!("common-save").to_string()
            } else {
                t!("common-create").to_string()
            },
            max_width: "max-w-2xl",
            on_close: move |_| on_close.call(()),
            on_submit: submit,
            busy: busy(),
            valid: wrong.is_empty(),
            div { class: "grid gap-4 sm:grid-cols-2",
                div {
                    label { class: FIELD_LABEL, r#for: "nr-name", {t!("pipe-col-name")} }
                    input {
                        id: "nr-name",
                        class: INPUT,
                        value: "{q.name}",
                        oninput: move |e| query.with_mut(|q| q.name = e.value()),
                    }
                }
                div {
                    label { class: FIELD_LABEL, r#for: "nr-folder", {t!("nr-folder")} }
                    input {
                        id: "nr-folder",
                        class: INPUT,
                        list: "nr-folders",
                        placeholder: "v4/CI",
                        value: "{q.folder}",
                        oninput: move |e| query.with_mut(|q| q.folder = e.value()),
                    }
                    datalist { id: "nr-folders",
                        for f in folders {
                            option { key: "{f}", value: "{f}" }
                        }
                    }
                }
            }
            div {
                label { class: FIELD_LABEL, r#for: "nr-collection", {t!("nr-collection")} }
                select {
                    id: "nr-collection",
                    class: INPUT,
                    onchange: move |e| query.with_mut(|q| q.collection = e.value()),
                    for c in collections.iter().filter(|c| c.pack.is_none()) {
                        option {
                            key: "{c.id}",
                            value: "{c.id}",
                            selected: c.id == q.collection,
                            "{c.name}"
                        }
                    }
                }
            }
            div {
                label { class: FIELD_LABEL, r#for: "nr-description", {t!("nr-description")} }
                input {
                    id: "nr-description",
                    class: INPUT,
                    value: "{q.description}",
                    oninput: move |e| query.with_mut(|q| q.description = e.value()),
                }
            }
            div {
                label { class: FIELD_LABEL, r#for: "nr-connector", {t!("nr-node-system")} }
                select {
                    id: "nr-connector",
                    class: INPUT,
                    onchange: move |e| {
                        let name = e.value();
                        let picked = connectors
                            .peek()
                            .iter()
                            .flatten()
                            .find(|c| c.name == name)
                            .map(|c| c.kind);
                        query
                            .with_mut(|q| {
                                if name.is_empty() {
                                    return set_tables(q);
                                }
                                q.connector = name;
                                let sql = matches!(
                                    picked,
                                    Some(ConnectorKind::Postgres | ConnectorKind::Mysql)
                                );
                                if sql {
                                    set_kind(q, QueryKind::Sql);
                                } else if q.kind == QueryKind::Sql {
                                    set_kind(q, QueryKind::Http);
                                }
                            });
                    },
                    option { value: "", selected: q.on_tables(), {t!("nr-tables")} }
                    // A connector that is gone stays written, for the person to see it.
                    if !q.connector.is_empty() && !known.iter().any(|c| c.name == q.connector) {
                        option { value: "{q.connector}", selected: true, "{q.connector}" }
                    }
                    for c in known.iter() {
                        option {
                            key: "{c.id}",
                            value: "{c.name}",
                            selected: c.name == q.connector,
                            "{c.name}"
                        }
                    }
                }
                if list.is_some_and(|l| l.is_empty()) {
                    p { class: FIELD_HELP, {t!("nr-no-connector")} }
                }
            }
            RequestFields {
                query: q.clone(),
                kinds,
                can_write: true,
                on_change: move |next| query.set(next),
            }
            if let Some(first) = wrong.first() {
                p { class: "text-sm text-slate", role: "status", {violation_text(first)} }
            }
            if let Some(e) = error() {
                p { class: FIELD_ERROR, role: "alert", "{e}" }
            }
        }
    }
}

fn kinds_of(known: &[Connector], q: &NamedQuery) -> Vec<QueryKind> {
    match known.iter().find(|c| c.name == q.connector).map(|c| c.kind) {
        Some(ConnectorKind::Rest) => vec![QueryKind::Http, QueryKind::Graphql],
        Some(_) => vec![QueryKind::Sql],
        None => vec![q.kind],
    }
}
