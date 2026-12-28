//! The connectors a named request may call (connectors.md D1292), and the collection each
//! serves. The same connectors as the tab of the Pipelines page, seen from the requests.

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::connectors::{Connector, ConnectorInput, ConnectorKind};
use pnex_core::named_query::NamedRequestCollection;

use super::collection_name;
use crate::api;
use crate::api::error_i18n::{localize, localize_code};
use crate::api::named_requests::CallFilter;
use crate::components::confirm::ConfirmDialog;
use crate::components::crud::filters::{FilterBar, SearchInput};
use crate::components::crud::pager::{page_slice, ListPager};
use crate::components::crud::states::ListStates;
use crate::components::crud::table::{Column, DataTable, RowKey};
use crate::components::side_drawer::SideDrawer;
use crate::components::ui::{
    BTN_DANGER, BTN_GHOST, BTN_PRIMARY_SM, BTN_SECONDARY_SM, FIELD_HELP, FIELD_LABEL, INPUT,
};
use crate::pages::pipelines::connector_form::ConnectorForm;
use crate::pages::pipelines::connectors::address;
use crate::state::access::can;

/// The connector as written, to change only the collection it serves.
fn served(c: &Connector, collection: String) -> ConnectorInput {
    ConnectorInput {
        name: c.name.clone(),
        kind: c.kind,
        host: c.host.clone(),
        port: c.port,
        database: c.database.clone(),
        username: c.username.clone(),
        tls: c.tls,
        rest: c.rest.clone(),
        webhook: c.webhook.clone(),
        s3: c.s3.clone(),
        password: None,
        collection,
        expected_version: Some(c.version),
    }
}

#[component]
pub(super) fn Connectors(
    collections: Vec<NamedRequestCollection>,
    on_calls: EventHandler<CallFilter>,
    on_changed: EventHandler<()>,
) -> Element {
    let mut reload = use_signal(|| 0u32);
    let search = use_signal(String::new);
    let page = use_signal(|| 0i64);
    let mut current = use_signal(|| None::<String>);
    let mut adding = use_signal(|| false);
    let list = use_resource(move || async move {
        let _ = reload();
        api::pipelines::connectors().await.map(|all| {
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
        })
    });
    let all: Vec<Connector> = match &*list.read() {
        Some(Ok(v)) => v.clone(),
        _ => Vec::new(),
    };
    let state = list.read().clone().map(|r| r.map(|_| ()));
    let names = collections.clone();
    let name_of = move |id: &str| {
        names
            .iter()
            .find(|c| c.id == id)
            .map(collection_name)
            .unwrap_or_default()
    };
    let folded = pnex_core::fold::fold(search().trim());
    let kept: Vec<Connector> = all
        .iter()
        .filter(|c| {
            pnex_core::fold::fold(&format!("{} {} {}", c.name, c.host, name_of(&c.collection)))
                .contains(&folded)
        })
        .cloned()
        .collect();
    let count = kept.len() as i64;
    let rows = page_slice(&kept, page());
    let shown = current().and_then(|id| all.iter().find(|c| c.id == id).cloned());
    let for_cell = name_of.clone();
    let columns = vec![
        Column::new(t!("pipe-col-name").to_string(), |c: &Connector| {
            rsx! {
                span { class: "font-medium text-ink wrap-anywhere", "{c.name}" }
            }
        }),
        Column::new(t!("nr-collection").to_string(), move |c: &Connector| {
            let name = for_cell(&c.collection);
            rsx! {
                if name.is_empty() {
                    span { class: "text-slate", {t!("nr-collection-none")} }
                } else {
                    span { class: "wrap-anywhere", "{name}" }
                }
            }
        }),
        Column::new(t!("nr-col-address").to_string(), |c: &Connector| {
            rsx! {
                span { class: "font-mono text-xs text-slate wrap-anywhere", {address(c)} }
            }
        })
        .secondary(),
        Column::new(t!("nr-col-key").to_string(), |c: &Connector| {
            rsx! {
                if c.has_password {
                    span { {t!("nr-key-set")} }
                } else {
                    span { class: "text-warn-text", {t!("nr-key-missing")} }
                }
            }
        })
        .secondary(),
    ];
    rsx! {
        div { class: "mb-4 flex flex-wrap items-center justify-between gap-3",
            p { class: "text-sm text-slate", {t!("nr-connectors-help")} }
            if can("connectors:write") {
                button {
                    class: BTN_PRIMARY_SM,
                    r#type: "button",
                    onclick: move |_| adding.set(true),
                    {t!("nr-connector-add")}
                }
            }
        }
        FilterBar {
            SearchInput {
                placeholder: t!("nr-connectors-search").to_string(),
                value: search,
                page,
                on_submit: move |_| {},
            }
        }
        ListStates {
            state,
            is_empty: kept.is_empty(),
            empty_message: t!("nr-connectors-empty").to_string(),
            div { class: "space-y-4",
                DataTable {
                    columns,
                    rows,
                    row_key: RowKey::new(|c: &Connector| c.id.clone()),
                    manifest: "Connector",
                    on_row_click: move |id: String| current.set(Some(id)),
                    active: shown.as_ref().map(|c| c.id.clone()),
                }
                ListPager { count, page }
            }
            if let Some(c) = shown {
                Panel {
                    key: "{c.id}",
                    connector: c,
                    collections: collections.clone(),
                    on_calls,
                    on_close: move |_| current.set(None),
                    on_changed: move |gone: bool| {
                        if gone {
                            current.set(None);
                        }
                        reload.with_mut(|r| *r += 1);
                        on_changed.call(());
                    },
                }
            }
        }
        if adding() {
            ConnectorForm {
                initial: None,
                on_close: move |_| adding.set(false),
                on_saved: move |c: Connector| {
                    adding.set(false);
                    current.set(Some(c.id));
                    reload.with_mut(|r| *r += 1);
                },
            }
        }
    }
}

/// One connector in the side drawer: the collection it serves, a test, its calls.
#[component]
fn Panel(
    connector: Connector,
    collections: Vec<NamedRequestCollection>,
    on_calls: EventHandler<CallFilter>,
    on_close: EventHandler<()>,
    /// `true` once it is deleted.
    on_changed: EventHandler<bool>,
) -> Element {
    let mut editing = use_signal(|| false);
    let mut removing = use_signal(|| false);
    let mut tested = use_signal(|| None::<String>);
    let mut busy = use_signal(|| false);
    let c = connector.clone();
    let can_write = can("connectors:write");
    let (for_test, for_delete, for_move) = (c.id.clone(), c.id.clone(), c.clone());
    let mut move_to = move |collection: String| {
        let input = served(&for_move, collection);
        let id = for_move.id.clone();
        busy.set(true);
        spawn(async move {
            match api::pipelines::save_connector(Some(&id), &input).await {
                Ok(_) => on_changed.call(false),
                Err(e) => crate::state::toasts::error(localize(&e)),
            }
            busy.set(false);
        });
    };
    let calls = |failed: &str| CallFilter {
        system: c.name.clone(),
        failed: failed.to_string(),
        ..Default::default()
    };
    let (all_calls, failed_calls) = (calls(""), calls("true"));
    rsx! {
        SideDrawer { title: c.name.clone(), subtitle: address(&c), on_close,
            if !c.has_password {
                p { class: "px-4 pt-4 text-sm text-warn-text", {t!("nr-key-missing-help")} }
            }
            div { class: "space-y-2 p-4",
                label { class: FIELD_LABEL, r#for: "nr-served", {t!("nr-collection")} }
                select {
                    id: "nr-served",
                    class: INPUT,
                    disabled: !can_write || busy(),
                    onchange: move |e| move_to(e.value()),
                    option { value: "", selected: c.collection.is_empty(), {t!("nr-collection-none")} }
                    for k in collections.iter() {
                        option {
                            key: "{k.id}",
                            value: "{k.id}",
                            selected: k.id == c.collection,
                            {collection_name(k)}
                        }
                    }
                }
                p { class: FIELD_HELP, {t!("nr-served-help")} }
            }
            div { class: "flex flex-wrap gap-2 border-t border-line p-4",
                if can_write {
                    button {
                        class: BTN_SECONDARY_SM,
                        r#type: "button",
                        onclick: move |_| editing.set(true),
                        {t!("db-edit")}
                    }
                }
                if can("connectors:test") {
                    button {
                        class: BTN_SECONDARY_SM,
                        r#type: "button",
                        disabled: busy(),
                        onclick: move |_| {
                            let id = for_test.clone();
                            busy.set(true);
                            spawn(async move {
                                let said = match api::pipelines::test_connector(&id).await {
                                    Ok(r) if r.ok => t!("nr-connector-test-ok").to_string(),
                                    Ok(r) => {
                                        let code = r.code.unwrap_or_default();
                                        localize_code(&code, None, &code)
                                    }
                                    Err(e) => localize(&e),
                                };
                                tested.set(Some(said));
                                busy.set(false);
                            });
                        },
                        {t!("nr-connector-test")}
                    }
                }
                if can("connectors:delete") {
                    button {
                        class: BTN_DANGER,
                        r#type: "button",
                        onclick: move |_| removing.set(true),
                        {t!("common-delete")}
                    }
                }
                if let Some(said) = tested() {
                    p { class: "w-full text-sm text-ink", role: "status", "{said}" }
                }
            }
            if can("external-calls:read") {
                div { class: "flex flex-wrap gap-2 border-t border-line p-4",
                    button {
                        class: BTN_GHOST,
                        r#type: "button",
                        onclick: move |_| on_calls.call(all_calls.clone()),
                        {t!("nr-calls-of-connector")}
                    }
                    button {
                        class: BTN_GHOST,
                        r#type: "button",
                        onclick: move |_| on_calls.call(failed_calls.clone()),
                        {t!("nr-errors-of-connector")}
                    }
                }
            }
        }
        if editing() {
            ConnectorForm {
                initial: Some(connector.clone()),
                on_close: move |_| editing.set(false),
                on_saved: move |_| {
                    editing.set(false);
                    // The last test spoke of the connector before this edit.
                    tested.set(None);
                    on_changed.call(false);
                },
            }
        }
        if removing() {
            ConfirmDialog {
                title: t!("pipe-connector-delete-title").to_string(),
                message: t!("pipe-connector-delete-message", name : connector.name.clone()).to_string(),
                confirm_label: t!("common-delete").to_string(),
                on_cancel: move |_| removing.set(false),
                on_confirm: move |_| {
                    removing.set(false);
                    let id = for_delete.clone();
                    spawn(async move {
                        match api::pipelines::delete_connector(&id).await {
                            Ok(()) => on_changed.call(true),
                            Err(e) => crate::state::toasts::error(localize(&e)),
                        }
                    });
                },
            }
        }
    }
}
