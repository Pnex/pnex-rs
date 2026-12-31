//! Page `/stations` (stations.md D1615-D1629): the stations of the org. A member declares
//! their own, gets the relay token once, and gives it to the admin who installs the pod
//! (D1624). The server checks every right; the page hides what the caller may not do.

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::stations::{name_is_valid, StationCreate, StationCreated, StationView, NAME_MAX};

use crate::api;
use crate::app::Route;
use crate::components::crud::form::FormDialog;
use crate::components::crud::layout::ListLayout;
use crate::components::crud::pager::{ListPager, PAGE_SIZE};
use crate::components::crud::states::ListStates;
use crate::components::crud::table::{Column, DataTable, RowKey};
use crate::components::modal::Modal;
use crate::components::ui::{FIELD_HELP, FIELD_LABEL, INPUT};
use crate::pages::outposts::Copyable;
use crate::state::access::can;
use crate::state::toasts;

mod detail;
pub use detail::StationDetail;

/// The only flavor with an image so far.
const FLAVOR: &str = "firefox";

/// Online, offline, or never linked, as a coloured dot and its word.
#[component]
fn StateDot(station: StationView) -> Element {
    let (dot, label) = match (station.online, station.last_seen_at.is_some()) {
        (true, _) => ("bg-ok", t!("stations-online")),
        (false, true) => ("bg-alarm", t!("stations-offline")),
        (false, false) => ("bg-idle", t!("stations-never")),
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

#[component]
pub fn Stations() -> Element {
    let mut reload = use_signal(|| 0u32);
    let mut adding = use_signal(|| false);
    let mut made = use_signal(|| Option::<StationCreated>::None);
    let page = use_signal(|| 0i64);
    let list = use_resource(move || {
        let offset = page() * PAGE_SIZE;
        async move {
            let _ = reload();
            api::stations::list(PAGE_SIZE, offset).await
        }
    });
    let (state, count, rows) = match &*list.value().read() {
        None => (None, 0, Vec::new()),
        Some(Ok(p)) => (Some(Ok(())), p.count, p.results.clone()),
        Some(Err(e)) => (Some(Err(e.clone())), 0, Vec::new()),
    };
    let nav = use_navigator();
    let columns = vec![
        Column::new(t!("stations-col-name").to_string(), |s: &StationView| {
            rsx! {
                span { class: "font-medium text-ink break-words", "{s.name}" }
            }
        }),
        Column::new(t!("stations-col-state").to_string(), |s: &StationView| {
            rsx! {
                StateDot { station: s.clone() }
            }
        }),
        Column::new(t!("stations-col-owner").to_string(), |s: &StationView| {
            rsx! { "{s.owner_name}" }
        })
        .secondary(),
        Column::new(t!("stations-col-flavor").to_string(), |s: &StationView| {
            rsx! { "{s.flavor}" }
        })
        .secondary(),
    ];
    rsx! {
        ListLayout {
            title: t!("stations-title").to_string(),
            subtitle: Some(t!("stations-subtitle").to_string()),
            can_write: can("stations:manage"),
            add_label: Some(t!("stations-add").to_string()),
            on_add: move |_| adding.set(true),
            on_refresh: move |_| reload.with_mut(|r| *r += 1),
            ListStates {
                state,
                is_empty: count == 0,
                empty_message: t!("stations-empty").to_string(),
                div { class: "space-y-4",
                    DataTable {
                        columns,
                        rows,
                        row_key: RowKey::new(|s: &StationView| s.id.clone()),
                        manifest: "Station",
                        on_row_click: move |id: String| {
                            nav.push(Route::StationDetail { id });
                        },
                    }
                    ListPager { count, page }
                }
            }
        }
        if adding() {
            NewStation {
                on_close: move |_| adding.set(false),
                on_created: move |created| {
                    adding.set(false);
                    made.set(Some(created));
                    reload.with_mut(|r| *r += 1);
                },
            }
        }
        if let Some(created) = made() {
            TokenDialog {
                created: created.clone(),
                on_close: move |_| {
                    made.set(None);
                    nav.push(Route::StationDetail {
                        id: created.station.id.clone(),
                    });
                },
            }
        }
    }
}

#[component]
fn NewStation(on_close: Callback<()>, on_created: Callback<StationCreated>) -> Element {
    let mut name = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let submit = move |_| {
        let input = StationCreate {
            name: name().trim().to_string(),
            flavor: FLAVOR.to_string(),
        };
        busy.set(true);
        spawn(async move {
            match api::stations::create(&input).await {
                Ok(created) => on_created.call(created),
                Err(e) => toasts::error(e),
            }
            busy.set(false);
        });
    };
    rsx! {
        FormDialog {
            title: t!("stations-add").to_string(),
            submit_label: t!("common-create").to_string(),
            on_close,
            on_submit: submit,
            busy: busy(),
            valid: name_is_valid(&name()),
            div {
                label { class: FIELD_LABEL, r#for: "station-name", {t!("stations-col-name")} }
                input {
                    id: "station-name",
                    class: INPUT,
                    maxlength: "{NAME_MAX}",
                    placeholder: "whatsapp",
                    value: "{name}",
                    oninput: move |e| name.set(e.value()),
                }
                p { class: FIELD_HELP, {t!("stations-name-help")} }
            }
            p { class: FIELD_HELP, {t!("stations-flavor-help", flavor : FLAVOR)} }
        }
    }
}

/// The release name of a station: Kubernetes names, short and lower case.
fn release(id: &str) -> String {
    format!("station-{}", id.chars().take(8).collect::<String>())
}

/// What the admin runs, from a checkout of pnex-rust (D1624).
fn install_commands(created: &StationCreated) -> String {
    let release = release(&created.station.id);
    format!(
        "kubectl create namespace pnex-stations\n\
         kubectl -n pnex-stations create secret generic {release} --from-literal=token={token}\n\
         helm upgrade --install {release} deploy/station/chart -n pnex-stations \\\n  \
         --set flavor={flavor} --set link.url={url} --set link.tokenSecret={release}",
        token = created.token,
        flavor = created.station.flavor,
        url = created.link_url,
    )
}

/// The token, shown this once, and how to install the pod with it.
#[component]
fn TokenDialog(created: StationCreated, on_close: Callback<()>) -> Element {
    let commands = install_commands(&created);
    rsx! {
        Modal {
            title: t!("stations-token-title", name : created.station.name.clone()).to_string(),
            max_width: "max-w-2xl".to_string(),
            on_close,
            div { class: "space-y-4",
                p { class: "text-sm text-ink", {t!("stations-token-once")} }
                Copyable { text: created.token.clone() }
                p { class: "text-sm text-ink", {t!("stations-token-install")} }
                Copyable { text: commands }
                p { class: FIELD_HELP, {t!("stations-token-after")} }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_commands_name_the_release_the_secret_and_the_link() {
        let created = StationCreated {
            station: StationView {
                id: "0b6c47f2-1111-2222-3333-444455556666".into(),
                name: "phone".into(),
                flavor: "firefox".into(),
                owner_id: 1,
                owner_name: "Alice".into(),
                mine: true,
                online: false,
                last_seen_at: None,
                created_at: "2026-12-31T00:00:00Z".into(),
            },
            token: "pnex_st_abc".into(),
            link_url: "wss://pnex.example.com/ws/stations/link".into(),
        };
        let text = install_commands(&created);
        assert!(text.contains("secret generic station-0b6c47f2 --from-literal=token=pnex_st_abc"));
        assert!(text.contains("--set link.url=wss://pnex.example.com/ws/stations/link"));
        assert!(text.contains("--set link.tokenSecret=station-0b6c47f2"));
    }
}
