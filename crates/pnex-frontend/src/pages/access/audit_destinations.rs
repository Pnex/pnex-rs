//! Where the audit trail goes (governance.md D1580-D1582): a SIEM over HTTP or
//! syslog, or a bucket. A person chooses each one; the server sends.

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::connectors::ConnectorKind;

use super::governance::SECTION_TITLE;
use crate::api;
use crate::api::error_i18n::localize;
use crate::api::governance::AuditDestination;
use crate::components::confirm::ConfirmDialog;
use crate::components::crud::form::FormDialog;
use crate::components::crud::layout::DANGER_BTN;
use crate::components::crud::states::ListStates;
use crate::components::crud::table::{Column, DataTable, RowKey};
use crate::components::ui::{BTN_SECONDARY_SM, FIELD_HELP, FIELD_LABEL, INPUT};
use crate::state::{access, toasts};

/// The body formats a SIEM over HTTP takes, and their labels.
fn formats() -> [(&'static str, String); 3] {
    [
        ("jsonl", t!("audit-format-jsonl").to_string()),
        ("splunk_hec", t!("audit-format-splunk-hec").to_string()),
        ("elastic_bulk", t!("audit-format-elastic-bulk").to_string()),
    ]
}

#[component]
pub(super) fn AuditDestinations() -> Element {
    let mut reload = use_signal(|| 0u32);
    let mut adding = use_signal(|| false);
    let mut removing = use_signal(|| None::<AuditDestination>);
    let list = use_resource(move || {
        let _ = reload();
        async move { api::governance::audit_destinations().await }
    });
    let (state, rows) = match &*list.read() {
        None => (None, Vec::new()),
        Some(Ok(v)) => (Some(Ok(())), v.clone()),
        Some(Err(e)) => (Some(Err(e.clone())), Vec::new()),
    };
    let can_delete = access::can("audit:delete");
    let columns = vec![
        Column::new(
            t!("audit-col-destination").to_string(),
            |d: &AuditDestination| {
                rsx! {
                    div { class: "text-sm font-medium text-ink break-words", "{d.connector_name}" }
                    if !d.path.is_empty() {
                        code { class: "text-xs text-slate break-all", "{d.path}" }
                    }
                }
            },
        ),
        Column::new(t!("audit-col-sent").to_string(), |d: &AuditDestination| {
            let until = d
                .sent_until
                .get(..16)
                .unwrap_or(&d.sent_until)
                .replace('T', " ");
            rsx! {
                div { class: "tabular-nums", "{d.sent}" }
                div { class: "text-xs text-slate", {t!("audit-sent-until", until : until)} }
            }
        })
        .secondary(),
        Column::new(t!("audit-col-state").to_string(), |d: &AuditDestination| {
            let text = match &d.last_error {
                Some(code) => crate::api::error_i18n::localize_code(code, None, code),
                None => t!("audit-state-ok").to_string(),
            };
            rsx! {
                span { class: if d.last_error.is_some() { "text-sm text-red-700" } else { "text-sm text-slate" },
                    "{text}"
                }
            }
        }),
        Column::new(String::new(), move |d: &AuditDestination| {
            let target = d.clone();
            rsx! {
                if can_delete {
                    button {
                        class: DANGER_BTN,
                        r#type: "button",
                        onclick: move |_| removing.set(Some(target.clone())),
                        {t!("common-delete")}
                    }
                }
            }
        })
        .header_sr_only()
        .actions(),
    ];
    rsx! {
        section { class: "space-y-3",
            div { class: "flex items-center justify-between gap-2",
                h2 { class: SECTION_TITLE, {t!("audit-destinations")} }
                if access::can("audit:write") {
                    button {
                        class: BTN_SECONDARY_SM,
                        r#type: "button",
                        onclick: move |_| adding.set(true),
                        {t!("audit-destination-add")}
                    }
                }
            }
            p { class: FIELD_HELP, {t!("audit-destinations-help")} }
            ListStates {
                state,
                is_empty: rows.is_empty(),
                empty_message: t!("audit-destinations-empty").to_string(),
                DataTable {
                    columns,
                    rows,
                    row_key: RowKey::new(|d: &AuditDestination| d.id.clone()),
                }
            }
        }
        if adding() {
            DestinationForm {
                on_close: move |_| adding.set(false),
                on_saved: move |_| {
                    adding.set(false);
                    reload.with_mut(|r| *r += 1);
                },
            }
        }
        if let Some(d) = removing() {
            ConfirmDialog {
                title: t!("audit-destination-delete-title").to_string(),
                message: t!("audit-destination-delete-message", name : d.connector_name.clone()).to_string(),
                confirm_label: t!("common-delete").to_string(),
                on_cancel: move |_| removing.set(None),
                on_confirm: move |_| {
                    let id = d.id.clone();
                    removing.set(None);
                    spawn(async move {
                        match api::governance::delete_audit_destination(&id).await {
                            Ok(()) => reload.with_mut(|r| *r += 1),
                            Err(e) => toasts::error(localize(&e)),
                        }
                    });
                },
            }
        }
    }
}

#[component]
fn DestinationForm(on_close: EventHandler<()>, on_saved: EventHandler<()>) -> Element {
    let connectors = use_resource(|| async { api::pipelines::connectors().await });
    let mut connector = use_signal(String::new);
    let mut format = use_signal(|| "jsonl".to_string());
    let mut path = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let usable: Vec<_> = match &*connectors.read() {
        Some(Ok(all)) => all
            .iter()
            .filter(|c| {
                matches!(
                    c.kind,
                    ConnectorKind::Rest | ConnectorKind::Syslog | ConnectorKind::S3
                )
            })
            .cloned()
            .collect(),
        _ => Vec::new(),
    };
    let rest = usable
        .iter()
        .any(|c| c.id == connector() && c.kind == ConnectorKind::Rest);
    let valid = !connector().is_empty() && (!rest || path().starts_with('/'));
    let submit = move |_| {
        let (id, f, p) = (connector(), format(), path());
        busy.set(true);
        spawn(async move {
            let (f, p) = if rest {
                (Some(f.as_str()), p.trim())
            } else {
                (None, "")
            };
            match api::governance::add_audit_destination(&id, f, p).await {
                Ok(_) => on_saved.call(()),
                Err(e) => toasts::error(localize(&e)),
            }
            busy.set(false);
        });
    };
    rsx! {
        FormDialog {
            title: t!("audit-destination-add").to_string(),
            submit_label: t!("pipe-save").to_string(),
            on_close: move |_| on_close.call(()),
            on_submit: submit,
            busy: busy(),
            valid,
            div { class: "space-y-4",
                div {
                    label { class: FIELD_LABEL, r#for: "audit-connector", {t!("audit-connector")} }
                    select {
                        id: "audit-connector",
                        class: INPUT,
                        value: "{connector}",
                        onchange: move |e| connector.set(e.value()),
                        option { value: "", {t!("audit-connector-pick")} }
                        for c in usable.iter() {
                            option { key: "{c.id}", value: "{c.id}", "{c.name}" }
                        }
                    }
                    p { class: FIELD_HELP, {t!("audit-connector-help")} }
                }
                if rest {
                    div {
                        label { class: FIELD_LABEL, r#for: "audit-format", {t!("audit-format")} }
                        select {
                            id: "audit-format",
                            class: INPUT,
                            value: "{format}",
                            onchange: move |e| format.set(e.value()),
                            for (value, label) in formats() {
                                option { key: "{value}", value: "{value}", "{label}" }
                            }
                        }
                    }
                    div {
                        label { class: FIELD_LABEL, r#for: "audit-path", {t!("audit-path")} }
                        input {
                            id: "audit-path",
                            class: INPUT,
                            value: "{path}",
                            placeholder: "/services/collector/event",
                            oninput: move |e| path.set(e.value()),
                        }
                        p { class: FIELD_HELP, {t!("audit-path-help")} }
                    }
                }
            }
        }
    }
}
