//! "Notices" tab of `/notifications` (notifications.md D1068): where the org e-mails
//! personal notices (its smtp channel or the system mail) and the text of each notice
//! kind (the org's own, or the default).

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::notice::NoticeTemplate;
use pnex_core::NotifyChannel;

use crate::api;
use crate::components::crud::table::{Column, DataTable, RowKey};
use crate::components::ui::{BTN_PRIMARY, BTN_SECONDARY, BTN_SECONDARY_SM, FIELD_HELP};
use crate::components::ui::{FIELD_LABEL, INPUT, PANEL};
use crate::state::toasts;

/// Name of a notice kind; an unknown kind shows as is.
pub fn kind_name(purpose: &str) -> String {
    match purpose {
        "proposal_request" => t!("notice-kind-proposal-request").to_string(),
        "proposal_reminder" => t!("notice-kind-proposal-reminder").to_string(),
        "proposal_escalated" => t!("notice-kind-proposal-escalated").to_string(),
        "proposal_expired" => t!("notice-kind-proposal-expired").to_string(),
        "outpost_journal_gap" => t!("notice-kind-outpost-journal-gap").to_string(),
        "process_late" => t!("notice-kind-process-late").to_string(),
        other => other.to_string(),
    }
}

fn lang() -> &'static str {
    if crate::i18n::current_tag().starts_with("fr") {
        "fr"
    } else {
        "en"
    }
}

#[component]
pub fn NoticesTab(channels: Vec<NotifyChannel>, can_write: bool) -> Element {
    let can_manage = crate::state::access::can("notify:manage");
    let mut reload = use_signal(|| 0u32);
    let mut editing = use_signal(|| None::<NoticeTemplate>);
    let settings = use_resource(move || async move {
        let _ = reload();
        api::notify::notice_settings().await
    });
    let templates = use_resource(move || async move {
        let _ = reload();
        api::notify::notice_templates(lang()).await
    });
    let smtp: Vec<NotifyChannel> = channels.into_iter().filter(|c| c.kind == "smtp").collect();
    let current = match &*settings.value().read() {
        Some(Ok(s)) => s.channel_id.map(|c| c.to_string()).unwrap_or_default(),
        _ => String::new(),
    };
    let rows = match &*templates.value().read() {
        Some(Ok(rows)) => rows.clone(),
        _ => Vec::new(),
    };
    let choose = move |e: Event<FormData>| {
        let channel = uuid::Uuid::parse_str(&e.value()).ok();
        spawn(async move {
            match api::notify::set_notice_settings(channel).await {
                Ok(_) => toasts::success("toast-notice-channel-saved"),
                Err(err) => toasts::error(err),
            }
            reload.with_mut(|r| *r += 1);
        });
    };
    let columns = vec![
        Column::new(t!("notices-col-kind").to_string(), |r: &NoticeTemplate| {
            rsx! { {kind_name(&r.purpose)} }
        })
        .with_td_class("font-medium text-gray-900"),
        Column::new(t!("notify-col-subject").to_string(), |r: &NoticeTemplate| {
            rsx! {
                span { class: "wrap-anywhere", {r.subject.clone().unwrap_or_default()} }
            }
        })
        .with_td_class("text-gray-600")
        .secondary(),
        Column::new(t!("notices-col-text").to_string(), |r: &NoticeTemplate| {
            rsx! {
                if r.overridden {
                    span { class: "rounded-md bg-signal-soft px-2 py-0.5 text-xs font-medium text-ink",
                        {t!("notices-text-own")}
                    }
                } else {
                    span { class: "text-xs text-slate", {t!("notices-text-default")} }
                }
            }
        }),
        Column::new(t!("common-actions").to_string(), move |r: &NoticeTemplate| {
            let edit = r.clone();
            let purpose = r.purpose.clone();
            rsx! {
                if can_write {
                    div { class: "flex gap-2",
                        button {
                            class: BTN_SECONDARY_SM,
                            r#type: "button",
                            onclick: move |_| editing.set(Some(edit.clone())),
                            {t!("notify-edit")}
                        }
                        if r.overridden {
                            button {
                                class: BTN_SECONDARY_SM,
                                r#type: "button",
                                onclick: move |_| {
                                    let purpose = purpose.clone();
                                    spawn(async move {
                                        match api::notify::reset_notice_template(&purpose).await {
                                            Ok(()) => toasts::success("toast-notice-text-reset"),
                                            Err(err) => toasts::error(err),
                                        }
                                        reload.with_mut(|r| *r += 1);
                                    });
                                },
                                {t!("notices-reset")}
                            }
                        }
                    }
                }
            }
        })
        .actions(),
    ];
    rsx! {
        div { class: "space-y-6",
            section { class: "{PANEL} p-5 space-y-3",
                h2 { class: "text-base font-semibold text-ink", {t!("notices-channel-title")} }
                p { class: "text-sm text-slate", {t!("notices-channel-help")} }
                label { class: FIELD_LABEL, r#for: "notice-channel", {t!("notices-channel-label")} }
                select {
                    id: "notice-channel",
                    class: "{INPUT} sm:max-w-md",
                    disabled: !can_manage,
                    onchange: choose,
                    option { value: "", selected: current.is_empty(), {t!("notices-system-mail")} }
                    for c in smtp {
                        option {
                            key: "{c.id}",
                            value: "{c.id}",
                            selected: current == c.id.to_string(),
                            {c.name.clone()}
                        }
                    }
                }
                if !can_manage {
                    p { class: FIELD_HELP, {t!("notices-channel-admins")} }
                }
            }
            section { class: "space-y-3",
                h2 { class: "text-base font-semibold text-ink", {t!("notices-texts-title")} }
                p { class: "text-sm text-slate", {t!("notices-texts-help")} }
                if let Some(Err(err)) = &*templates.value().read() {
                    p { class: "text-sm text-alarm", {api::error_i18n::localize(err)} }
                }
                DataTable {
                    columns,
                    rows,
                    row_key: RowKey::new(|r: &NoticeTemplate| r.purpose.clone()),
                }
            }
        }
        if let Some(t) = editing() {
            NoticeTextDialog {
                key: "{t.purpose}",
                template: t,
                on_close: move |_| editing.set(None),
                on_saved: move |_| {
                    editing.set(None);
                    reload.with_mut(|r| *r += 1);
                },
            }
        }
    }
}

#[component]
fn NoticeTextDialog(
    template: NoticeTemplate,
    on_close: Callback<()>,
    on_saved: Callback<()>,
) -> Element {
    let mut subject = use_signal(|| template.subject.clone().unwrap_or_default());
    let mut body = use_signal(|| template.body.clone());
    let mut saving = use_signal(|| false);
    let (purpose, revision) = (template.purpose.clone(), template.revision.clone());
    let save = move |_| {
        if saving() {
            return;
        }
        saving.set(true);
        let (purpose, revision) = (purpose.clone(), revision.clone());
        spawn(async move {
            match api::notify::set_notice_template(&purpose, &revision, &subject(), &body()).await {
                Ok(_) => {
                    toasts::success("toast-notice-text-saved");
                    on_saved.call(());
                }
                Err(err) => toasts::error(err),
            }
            saving.set(false);
        });
    };
    rsx! {
        crate::components::modal::Modal {
            title: kind_name(&template.purpose),
            max_width: "max-w-lg".to_string(),
            on_close,
            div { class: "space-y-4",
                div {
                    label { class: FIELD_LABEL, r#for: "notice-subject", {t!("notify-col-subject")} }
                    input {
                        id: "notice-subject",
                        class: INPUT,
                        value: "{subject}",
                        oninput: move |e| subject.set(e.value()),
                    }
                }
                div {
                    label { class: FIELD_LABEL, r#for: "notice-body", {t!("notices-body")} }
                    textarea {
                        id: "notice-body",
                        class: "{INPUT} font-mono",
                        rows: 7,
                        value: "{body}",
                        oninput: move |e| body.set(e.value()),
                    }
                    p { class: FIELD_HELP, {t!("notices-vars-help")} }
                }
                p { class: "text-xs text-slate", {t!("notices-own-all-languages")} }
                div { class: "flex justify-end gap-2",
                    button {
                        class: BTN_SECONDARY,
                        r#type: "button",
                        onclick: move |_| on_close.call(()),
                        {t!("common-cancel")}
                    }
                    button {
                        class: BTN_PRIMARY,
                        r#type: "button",
                        disabled: saving() || body().trim().is_empty(),
                        onclick: save,
                        {t!("common-save")}
                    }
                }
            }
        }
    }
}
