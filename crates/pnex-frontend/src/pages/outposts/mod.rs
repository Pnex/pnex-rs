//! Page `/outposts` (it-operations.md D1018): the outposts of the org, one per environment,
//! declared here and enrolled with a code shown once. The server checks every right; the
//! page hides what the caller may not do.

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::outposts::{
    name_is_valid, OutpostCode, OutpostCreate, OutpostView, KEEP_ROWS_HOURS_DEFAULT,
    KEEP_ROWS_HOURS_MAX,
};

use crate::api;
use crate::app::Route;
use crate::components::badges::date_label;
use crate::components::crud::form::FormDialog;
use crate::components::crud::layout::ListLayout;
use crate::components::crud::pager::{ListPager, PAGE_SIZE};
use crate::components::crud::states::ListStates;
use crate::components::crud::table::{Column, DataTable, RowKey};
use crate::components::modal::Modal;
use crate::components::ui::{BTN_SECONDARY_SM, FIELD_HELP, FIELD_LABEL, INPUT};
use crate::state::access::can;
use crate::state::toasts;

mod approvals;
mod detail;
mod subscriptions;
pub use detail::OutpostDetail;
pub(super) use detail::{is_open, ReadDrawer};

/// Online, silent, or never enrolled, as a coloured dot and its word.
#[component]
pub(super) fn PresenceDot(online: bool, seen: bool) -> Element {
    let (dot, label) = match (online, seen) {
        (true, _) => ("bg-ok", t!("outposts-online")),
        (false, true) => ("bg-alarm", t!("outposts-offline")),
        (false, false) => ("bg-idle", t!("outposts-never")),
    };
    rsx! {
        span { class: "inline-flex items-center gap-1.5 whitespace-nowrap",
            span {
                class: "h-2 w-2 shrink-0 rounded-full {dot}",
                aria_hidden: "true",
            }
            {label}
        }
    }
}

pub(super) fn seen_label(at: Option<&str>) -> String {
    at.map(date_label).unwrap_or_else(|| "—".to_string())
}

/// The hours typed, when the server takes them.
pub(super) fn hours(text: &str) -> Option<i32> {
    let n = text.trim().parse().ok()?;
    (1..=KEEP_ROWS_HOURS_MAX).contains(&n).then_some(n)
}

#[component]
pub fn Outposts() -> Element {
    let mut reload = use_signal(|| 0u32);
    let mut adding = use_signal(|| false);
    let mut code = use_signal(|| Option::<(String, OutpostCode)>::None);
    let page = use_signal(|| 0i64);
    let list = use_resource(move || {
        let offset = page() * PAGE_SIZE;
        async move {
            let _ = reload();
            api::outposts::list(PAGE_SIZE, offset).await
        }
    });
    let (state, count, rows) = match &*list.value().read() {
        None => (None, 0, Vec::new()),
        Some(Ok(p)) => (Some(Ok(())), p.count, p.results.clone()),
        Some(Err(e)) => (Some(Err(e.clone())), 0, Vec::new()),
    };
    let nav = use_navigator();
    let columns = vec![
        Column::new(
            t!("outposts-col-environment").to_string(),
            |o: &OutpostView| {
                rsx! {
                    span { class: "font-medium text-ink break-words", "{o.environment}" }
                }
            },
        ),
        Column::new(t!("outposts-col-state").to_string(), |o: &OutpostView| {
            rsx! {
                PresenceDot { online: o.online, seen: o.last_seen_at.is_some() }
            }
        }),
        Column::new(t!("outposts-last-seen").to_string(), |o: &OutpostView| {
            let seen = seen_label(o.last_seen_at.as_deref());
            rsx! {
                span { class: "whitespace-nowrap tabular-nums", "{seen}" }
            }
        })
        .secondary(),
        Column::new(t!("outposts-version").to_string(), |o: &OutpostView| {
            let version = o.outpost_version.clone().unwrap_or_else(|| "—".to_string());
            rsx! { "{version}" }
        })
        .secondary(),
        Column::new(t!("outposts-keep").to_string(), |o: &OutpostView| {
            rsx! {
                {t!("outposts-keep-value", hours : o.keep_rows_hours)}
            }
        })
        .secondary(),
    ];
    rsx! {
        ListLayout {
            title: t!("outposts-title").to_string(),
            subtitle: Some(t!("outposts-subtitle").to_string()),
            can_write: can("outposts:manage"),
            add_label: Some(t!("outposts-add").to_string()),
            on_add: move |_| adding.set(true),
            on_refresh: move |_| reload.with_mut(|r| *r += 1),
            ListStates {
                state,
                is_empty: count == 0,
                empty_message: t!("outposts-empty").to_string(),
                div { class: "space-y-4",
                    DataTable {
                        columns,
                        rows,
                        row_key: RowKey::new(|o: &OutpostView| o.id.clone()),
                        manifest: "Outpost",
                        on_row_click: move |id: String| {
                            nav.push(Route::OutpostDetail { id });
                        },
                    }
                    ListPager { count, page }
                }
            }
        }
        if adding() {
            NewOutpost {
                on_close: move |_| adding.set(false),
                on_created: move |made| {
                    adding.set(false);
                    code.set(Some(made));
                    reload.with_mut(|r| *r += 1);
                },
            }
        }
        if let Some((environment, made)) = code() {
            CodeDialog {
                environment,
                code: made.clone(),
                on_close: move |_| {
                    code.set(None);
                    nav.push(Route::OutpostDetail {
                        id: made.outpost_id.clone(),
                    });
                },
            }
        }
    }
}

#[component]
fn NewOutpost(on_close: Callback<()>, on_created: Callback<(String, OutpostCode)>) -> Element {
    let mut environment = use_signal(String::new);
    let keep = use_signal(|| KEEP_ROWS_HOURS_DEFAULT.to_string());
    let mut busy = use_signal(|| false);
    let submit = move |_| {
        let Some(keep_rows_hours) = hours(&keep()) else {
            return;
        };
        let input = OutpostCreate {
            environment: environment().trim().to_string(),
            keep_rows_hours,
        };
        busy.set(true);
        spawn(async move {
            match api::outposts::create(&input).await {
                Ok(code) => on_created.call((input.environment, code)),
                Err(e) => toasts::error(e),
            }
            busy.set(false);
        });
    };
    rsx! {
        FormDialog {
            title: t!("outposts-add").to_string(),
            submit_label: t!("common-create").to_string(),
            on_close,
            on_submit: submit,
            busy: busy(),
            valid: name_is_valid(environment().trim()) && hours(&keep()).is_some(),
            div {
                label { class: FIELD_LABEL, r#for: "outpost-environment",
                    {t!("outposts-col-environment")}
                }
                input {
                    id: "outpost-environment",
                    class: INPUT,
                    maxlength: "64",
                    placeholder: "shop-prod",
                    value: "{environment}",
                    oninput: move |e| environment.set(e.value()),
                }
                p { class: FIELD_HELP, {t!("outposts-environment-help")} }
            }
            KeepField { keep }
        }
    }
}

#[component]
pub(super) fn KeepField(keep: Signal<String>) -> Element {
    let mut keep = keep;
    rsx! {
        div {
            label { class: FIELD_LABEL, r#for: "outpost-keep", {t!("outposts-keep")} }
            input {
                id: "outpost-keep",
                class: INPUT,
                r#type: "number",
                min: "1",
                max: "{KEEP_ROWS_HOURS_MAX}",
                value: "{keep}",
                oninput: move |e| keep.set(e.value()),
            }
            p { class: FIELD_HELP, {t!("outposts-keep-help", max : KEEP_ROWS_HOURS_MAX)} }
        }
    }
}

/// The lines of the policy that name this server and this environment.
fn policy_start(environment: &str, server_url: &str) -> String {
    format!(
        "apiVersion: pnex.io/outpost/v1\n\
         environment: {environment}\n\
         server:\n  \
         url: {server_url}\n  \
         ca_file: /etc/pnex-outpost/server-ca.pem\n  \
         identity_file: /var/lib/pnex-outpost/identity.pem"
    )
}

/// Where the code goes, for each way to install.
fn code_commands(code: &str) -> String {
    format!(
        "# Kubernetes\n\
         kubectl create secret generic pnex-outpost-code --from-literal=code={code}\n\n\
         # Docker\n\
         PNEX_OUTPOST_CODE={code} docker compose up -d\n\n\
         # systemd: /etc/pnex-outpost/code.env\n\
         PNEX_OUTPOST_CODE={code}"
    )
}

/// The code, shown this once, and what to do with it.
#[component]
pub(super) fn CodeDialog(
    environment: String,
    code: OutpostCode,
    on_close: Callback<()>,
) -> Element {
    let policy = policy_start(&environment, &code.server_url);
    let commands = code_commands(&code.code);
    rsx! {
        Modal {
            title: t!("outposts-code-title", environment : environment.clone()).to_string(),
            max_width: "max-w-2xl".to_string(),
            on_close,
            div { class: "space-y-4",
                p { class: "text-sm text-ink",
                    {t!("outposts-code-once", expires : date_label(& code.expires_at))}
                }
                Copyable { text: code.code.clone() }
                p { class: "text-sm text-ink", {t!("outposts-code-policy")} }
                Copyable { text: policy }
                if let Some(pem) = code.server_ca_pem.clone() {
                    p { class: "text-sm text-ink", {t!("outposts-code-ca")} }
                    Copyable { text: pem }
                } else {
                    p { class: "text-sm text-ink", {t!("outposts-code-ca-public")} }
                }
                p { class: "text-sm text-ink", {t!("outposts-code-give")} }
                Copyable { text: commands }
                p { class: FIELD_HELP, {t!("outposts-code-after")} }
            }
        }
    }
}

#[component]
pub(crate) fn Copyable(text: String) -> Element {
    let copied = text.clone();
    rsx! {
        div { class: "flex items-start gap-2",
            pre { class: "min-w-0 max-h-48 flex-1 overflow-auto rounded-md bg-gray-50 p-3 font-mono text-xs leading-5 text-ink",
                "{text}"
            }
            button {
                class: BTN_SECONDARY_SM,
                r#type: "button",
                onclick: move |_| {
                    crate::util::copy_text(&copied);
                    toasts::info(t!("outposts-copied").to_string());
                },
                {t!("outposts-copy")}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hours_follow_the_server() {
        assert_eq!(hours(" 24 "), Some(24));
        for bad in ["", "0", "721", "-1", "1.5", "day"] {
            assert_eq!(hours(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_start_of_the_policy_is_yaml_of_two_levels() {
        let text = policy_start("shop-prod", "https://pnex.example.com:4443");
        assert!(text
            .contains("\nenvironment: shop-prod\nserver:\n  url: https://pnex.example.com:4443\n"));
        assert!(text.ends_with("\n  identity_file: /var/lib/pnex-outpost/identity.pem"));
    }
}
