//! The catalogue of APIs (connector-catalog.md D1324): every API the server ships requests
//! for. Adding one gives the org its collection and its connector, to try for real.

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::connectors::RestAuth;
use pnex_core::named_query::{ApiService, ApiServiceAdd};

use crate::api;
use crate::api::error_i18n::localize;
use crate::components::crud::filters::{FilterBar, SearchInput};
use crate::components::crud::form::FormDialog;
use crate::components::crud::pager::ListPager;
use crate::components::crud::states::ListStates;
use crate::components::crud::table::{Column, DataTable, RowKey};
use crate::components::ui::{BTN_SECONDARY_SM, FIELD_ERROR, FIELD_HELP, FIELD_LABEL, INPUT};
use crate::state::access::can;

const PAGE: i64 = 25;

fn auth_label(a: RestAuth) -> String {
    match a {
        RestAuth::None => t!("nr-api-auth-none"),
        RestAuth::Bearer => t!("nr-api-auth-bearer"),
        RestAuth::Header => t!("nr-api-auth-header"),
        RestAuth::Basic => t!("nr-api-auth-basic"),
        RestAuth::Oauth2ClientCredentials => t!("nr-api-auth-oauth2"),
    }
    .to_string()
}

/// Whether adding it needs a user name or a client id.
fn needs_user(s: &ApiService) -> bool {
    matches!(s.auth, RestAuth::Basic | RestAuth::Oauth2ClientCredentials)
}

#[component]
pub(super) fn Catalogue(
    reload: Signal<u32>,
    /// The collection of an API just added, or added before.
    on_open: EventHandler<String>,
) -> Element {
    let search = use_signal(String::new);
    let page = use_signal(|| 0i64);
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    // The API that needs a server or a user name from the org.
    let mut asking = use_signal(|| None::<ApiService>);
    let mut host = use_signal(String::new);
    let mut username = use_signal(String::new);
    let list = use_resource(move || {
        let (term, p) = (search(), page());
        async move {
            let _ = reload();
            api::named_requests::services(&term, PAGE, p * PAGE).await
        }
    });
    let (state, count, rows) = match &*list.read() {
        None => (None, 0, Vec::new()),
        Some(Ok(p)) => (Some(Ok(())), p.count, p.results.clone()),
        Some(Err(e)) => (Some(Err(e.clone())), 0, Vec::new()),
    };
    let add = use_callback(move |(key, input): (String, ApiServiceAdd)| {
        busy.set(true);
        error.set(None);
        spawn(async move {
            match api::named_requests::add_service(&key, &input).await {
                Ok(c) => {
                    asking.set(None);
                    on_open.call(c.id);
                }
                Err(e) => error.set(Some(localize(&e))),
            }
            busy.set(false);
        });
    });
    let columns = vec![
        Column::new(t!("nr-api").to_string(), |s: &ApiService| {
            rsx! {
                span { class: "block font-medium text-ink wrap-anywhere", "{s.name}" }
                span { class: "block text-xs text-slate wrap-anywhere",
                    if s.host.is_empty() {
                        {t!("nr-api-own-server")}
                    } else {
                        "{s.host}"
                    }
                }
            }
        }),
        Column::new(t!("nr-col-requests").to_string(), |s: &ApiService| {
            rsx! {
                span { class: "tabular-nums", "{s.requests}" }
            }
        }),
        Column::new(t!("nr-api-auth").to_string(), |s: &ApiService| {
            let label = auth_label(s.auth);
            rsx! { "{label}" }
        })
        .secondary(),
        Column::new(String::new(), move |s: &ApiService| {
            let service = s.clone();
            let open_id = format!("api.{}", s.key);
            rsx! {
                if s.added {
                    button {
                        class: BTN_SECONDARY_SM,
                        r#type: "button",
                        onclick: move |_| on_open.call(open_id.clone()),
                        {t!("nr-api-open")}
                    }
                } else if can("connectors:write") {
                    button {
                        class: BTN_SECONDARY_SM,
                        r#type: "button",
                        disabled: busy(),
                        onclick: move |_| {
                            error.set(None);
                            if service.host.is_empty() || needs_user(&service) {
                                host.set(service.host.clone());
                                username.set(String::new());
                                asking.set(Some(service.clone()));
                            } else {
                                add.call((service.key.clone(), ApiServiceAdd::default()));
                            }
                        },
                        {t!("nr-api-add")}
                    }
                }
            }
        })
        .header_sr_only()
        .actions(),
    ];
    rsx! {
        p { class: "{FIELD_HELP} mb-3", {t!("nr-api-help")} }
        FilterBar {
            SearchInput {
                placeholder: t!("nr-api-search").to_string(),
                value: search,
                page,
                on_submit: move |_| {},
            }
        }
        if let (Some(e), None) = (error(), asking()) {
            p { class: FIELD_ERROR, role: "alert", "{e}" }
        }
        ListStates {
            state,
            is_empty: rows.is_empty(),
            empty_message: t!("nr-api-none-found").to_string(),
            div { class: "space-y-4",
                DataTable {
                    columns,
                    rows,
                    row_key: RowKey::new(|s: &ApiService| s.key.clone()),
                }
                ListPager { count, page, page_size: PAGE }
            }
        }
        if let Some(s) = asking() {
            FormDialog {
                title: t!("nr-api-add-title", name : s.name.clone()).to_string(),
                submit_label: t!("nr-api-add").to_string(),
                on_close: move |_| asking.set(None),
                on_submit: {
                    let key = s.key.clone();
                    move |_| {
                        let input = ApiServiceAdd {
                            host: Some(host.peek().trim().to_string()),
                            username: Some(username.peek().trim().to_string()),
                        };
                        add.call((key.clone(), input));
                    }
                },
                busy: busy(),
                valid: !host.read().trim().is_empty()
                    && (!needs_user(&s) || !username.read().trim().is_empty()),
                div {
                    label { class: FIELD_LABEL, r#for: "nrs-host", {t!("nr-api-host")} }
                    input {
                        id: "nrs-host",
                        class: INPUT,
                        placeholder: "forge.example.com",
                        value: "{host}",
                        oninput: move |e| host.set(e.value()),
                    }
                    p { class: FIELD_HELP, {t!("nr-api-host-help")} }
                }
                if needs_user(&s) {
                    div {
                        label { class: FIELD_LABEL, r#for: "nrs-user", {t!("nr-api-user")} }
                        input {
                            id: "nrs-user",
                            class: INPUT,
                            value: "{username}",
                            oninput: move |e| username.set(e.value()),
                        }
                        p { class: FIELD_HELP, {t!("nr-api-user-help")} }
                    }
                }
                if let Some(e) = error() {
                    p { class: FIELD_ERROR, role: "alert", "{e}" }
                }
            }
        }
    }
}
