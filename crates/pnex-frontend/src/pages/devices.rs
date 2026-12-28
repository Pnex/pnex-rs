//! Device management — port of the React `Devices.tsx` onto the Phase 4 API:
//! filterable list (type, status, device_id), registration through the modal
//! wizard (`components/device_wizard.rs`: auto build tracked in a modal, Python
//! snippet for customs), detail (provisioning token, JSON
//! metadata), deletion. Org scoping comes from the client (`X-Org-Id`), writing
//! is reserved to owner/admin (the server enforces, the UI hides).
//!
//! The detail is driven by a local `selected` + `key` signal (see orgs.rs).

use std::collections::HashSet;
use std::time::Duration;

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::Device;

use crate::api;
use crate::components::badges::{date_label, phase_badge};
use crate::components::board_pinout_editor as board_pinout;
use crate::components::crud::filters::{FilterBar, LabelFilterInput, SearchInput};
use crate::components::crud::layout::ListLayout;
use crate::components::crud::pager::{ListPager, PAGE_SIZE};
use crate::components::crud::states::ListStates;
use crate::components::crud::table::{Column, DataTable, RowKey};
use crate::components::edge_refs_picker::{PnexHostPicker, WifiCredentialPicker};
use crate::components::flash_modal::FlashModal;
use crate::components::gerbe::Gerbe;
use crate::components::icons;
use crate::components::labels_editor::{use_row_labels, LabelChips};
use crate::components::modal::Modal;
use crate::components::ui::{BTN_PRIMARY, BTN_SECONDARY, BTN_SECONDARY_SM};
use crate::components::ui::{INPUT, TAB, TAB_ACTIVE, TAB_BAR};
use crate::flash;
use crate::state::devices::OPEN_DEVICE;
use crate::state::{org, toasts};
use crate::util::{save_blob, sleep};

/// Target of the OTA deployment modal — everything the modal must show
/// and decide: target vs current version, freshness of the build relative
/// to the embedded sources, rebuild shortcut.
#[derive(Clone, PartialEq)]
struct OtaTarget {
    device_pk: i64,
    device_id: String,
    /// Newest deployable build: (version, build date when known) — None =
    /// no deployable build.
    latest_build: Option<(String, Option<String>)>,
    /// Current version announced by the device (None = never announced).
    device_version: Option<String>,
    /// The build compiles a firmware tree older than the current
    /// server (sources_stale) → warning + rebuild shortcut.
    stale: bool,
    can_rebuild: bool,
    /// Device model (rebuild shortcut — custom types excluded, O3).
    model: String,
}

/// Devices and edge agents (D95: an agent is a device) share one page;
/// the `Agent` type filter narrows the list to agents.
#[component]
pub fn Devices() -> Element {
    let mut reload = use_signal(|| 0u32);
    let mut selected = use_signal(|| None::<i64>);

    // Global search deep link (D69): consume the requested device id once
    // (guard prevents the effect from re-arming — see flows.rs comment).
    let mut deep_link_done = use_signal(|| false);
    use_effect(move || {
        if deep_link_done() {
            return;
        }
        if let Some(id) = OPEN_DEVICE() {
            selected.set(Some(id));
            OPEN_DEVICE.with_mut(|f| *f = None);
            deep_link_done.set(true);
        }
    });
    let mut filter_type = use_signal(|| "all".to_string());
    let mut filter_status = use_signal(|| "all".to_string());
    let mut filter_capability = use_signal(String::new);
    let search = use_signal(|| {
        crate::state::devices::DEVICES_SEARCH
            .with_mut(Option::take)
            .unwrap_or_default()
    });
    // D42: effective label filter ("name" or "name:value").
    let filter_label = use_signal(String::new);
    // Current page (0-based) — reset to 0 on every filter change.
    let mut page = use_signal(|| 0i64);
    // Registration wizard (mount/unmount = clean state on each opening).
    let mut wizard_open = use_signal(|| false);
    // Target of the rebuild modal (device_id, model).
    let mut rebuild_target = use_signal(|| None::<(i64, String, String)>);
    // Target of the browser flash modal (device_id).
    let mut flash_target = use_signal(|| None::<(i64, String, bool)>);
    // Target of the OTA deployment modal (OtaTarget struct — infra).
    let mut ota_target = use_signal(|| None::<OtaTarget>);
    // Polling: a single timer at a time, restarted while a build is in flight.
    let mut polling = use_signal(|| false);
    // Row selection (device pk as string) + open bulk modal (true = build,
    // false = OTA).
    let mut bulk_selected = use_signal(HashSet::<String>::new);
    let mut bulk_modal = use_signal(|| None::<bool>);

    let can_write = crate::state::access::can("devices:write");

    let list = use_resource(move || {
        let filters = api::devices::DeviceFilters {
            device_type: match filter_type().as_str() {
                "all" => None,
                other => Some(other.to_string()),
            },
            capability: {
                let value = filter_capability().trim().to_string();
                if value.is_empty() {
                    None
                } else {
                    Some(value)
                }
            },
            device_id: None,
            search: {
                let value = search().trim().to_string();
                if value.is_empty() {
                    None
                } else {
                    Some(value)
                }
            },
            active: match filter_status().as_str() {
                "true" => Some(true),
                "false" => Some(false),
                _ => None,
            },
            label: {
                let value = filter_label().trim().to_string();
                if value.is_empty() {
                    None
                } else {
                    Some(value)
                }
            },
            limit: Some(PAGE_SIZE),
            offset: Some(page() * PAGE_SIZE),
        };
        async move {
            let _ = reload();
            api::devices::list(&filters).await
        }
    });

    // Capabilities for the filter (the wizard loads its own catalogue).
    let capabilities = use_resource(|| async move { api::devices::capabilities().await });

    // ~5 s polling while a build of a device on the page is queued/running
    // (Firmware column — the notification WS stays deferred) — or while an
    // OTA deployment is active on a device on the page.
    if let Some(Ok(paged)) = &*list.read() {
        let in_flight = paged.results.iter().any(|device| {
            device.ota.is_some()
                || device.latest_build.as_ref().is_some_and(|build| {
                    matches!(
                        Some(build.build_phase.as_str()),
                        Some("queued") | Some("running")
                    )
                })
        });
        if in_flight && !polling() {
            polling.set(true);
            spawn(async move {
                sleep(Duration::from_secs(5)).await;
                polling.set(false);
                reload.with_mut(|r| *r += 1);
            });
        }
    }

    // D42: own labels of the page rows, one batch per list (re)load.
    let row_labels = use_row_labels(pnex_core::resources::KIND_DEVICE, move || {
        match &*list.value().read() {
            Some(Ok(paged)) => paged.results.iter().map(|d| d.id.to_string()).collect(),
            _ => Vec::new(),
        }
    });

    // Synchronous read of the resource (CRUD foundation doctrine).
    let (list_state, is_empty, count, rows) = match &*list.value().read() {
        None => (None, false, 0, Vec::new()),
        Some(Ok(paged)) => (
            Some(Ok(())),
            paged.results.is_empty() && paged.count == 0,
            paged.count,
            paged.results.clone(),
        ),
        Some(Err(err)) => (Some(Err(err.clone())), false, 0, Vec::new()),
    };

    // Table columns — the action closures capture the page's (Copy)
    // signals; the row helpers (badges, download,
    // flash) reproduce the exact rendering of the old device_row.
    let columns = vec![
        Column::new(t!("devices-col-id").to_string(), move |device: &Device| {
            let labels = row_labels.get(&device.id.to_string()).cloned().unwrap_or_default();
            rsx! {
                code { class: "text-sm", {device.device_id.clone()} }
                LabelChips { labels }
            }
        })
        .with_td_class("font-medium text-gray-900"),
        Column::new(t!("devices-col-type").to_string(), |device: &Device| {
            let (type_badge_class, type_label) = type_badge(device.device_type.name());
            rsx! {
                span { class: "inline-flex items-center px-2.5 py-0.5 rounded-full text-xs font-medium {type_badge_class}",
                    {type_label}
                }
            }
        }).secondary(),
        Column::new(t!("devices-col-model").to_string(), |device: &Device| {
            rsx! { {device.predefined_device_name.clone()} }
        })
        .with_td_class("text-gray-600").secondary(),
        Column::new(t!("devices-col-status").to_string(), |device: &Device| {
            rsx! {
                div { class: "flex flex-col gap-0.5",
                    if device.active {
                        span { class: "inline-flex items-center px-2.5 py-0.5 rounded-full text-xs font-medium bg-green-100 text-green-800 w-fit",
                            {t!("devices-status-active")}
                        }
                    } else {
                        span { class: "inline-flex items-center px-2.5 py-0.5 rounded-full text-xs font-medium bg-gray-100 text-gray-600 w-fit",
                            {t!("devices-status-inactive")}
                        }
                    }
                    {last_seen_label(&device.last_seen)}
                }
            }
        }),
        Column::new(
            t!("devices-col-firmware").to_string(),
            move |device: &Device| {
                // Browser agent (D255): no firmware, no version.
                if device.predefined_device_name == pnex_core::BROWSER_AGENT_PREDEF {
                    return rsx! {
                        span { class: "text-xs text-gray-500", "—" }
                    };
                }
                // Edge agent (D95): no firmware — show the agent version.
                if device.predefined_device_name == pnex_core::EDGE_AGENT_PREDEF {
                    let version = device.fw_version.clone().unwrap_or_else(|| "—".into());
                    return rsx! {
                        span { class: "font-mono text-xs text-gray-500", "pnex-agent {version}" }
                    };
                }
                // Badge + date of the last build, download if successful.
                let firmware = device.latest_build.as_ref().map(|build| {
                    let (class, label) = phase_badge(Some(build.build_phase.as_str()));
                    (class, label, date_label(&build.updated_at), build.build_phase == pnex_core::BuildPhase::Succeeded)
                });
                // Failed build: its reason as the badge tooltip (O4).
                let failure_hint = device
                    .latest_build
                    .as_ref()
                    .and_then(|b| b.failure_code.as_deref())
                    .map(crate::components::build_failure::build_failure_text)
                    .unwrap_or_default();
                let downloadable = firmware.as_ref().is_some_and(|f| f.3);
                let download_id = device.device_id.clone();
                let flash_pk = device.id;
                let flash_generic = device.predefined_device_name == "generic_esp8266";
                let flash_id = device.device_id.clone();
                // OTA: the button shows as soon as the device has attested the
                // `ota` cap and no deployment is active — even WITHOUT a successful
                // build (the modal handles the "no firmware" state: deploy
                // greyed + rebuild shortcut).
                // Version status: running (announce) vs newest deployable.
                let status_badge = fw_status(device).map(fw_status_badge);
                let deployable = device
                    .latest_build
                    .as_ref()
                    .and_then(|b| b.deployable_version.clone());
                let ota_ready = device.ota_ready && device.ota.is_none();
                let ota_connected = device.connected;
                // OTA target = newest deployable build; its date is known
                // only when it is also the newest record.
                let ota_latest = device.latest_build.as_ref().and_then(|b| {
                    let version = b.deployable_version.clone()?;
                    let date = (b.fw_version.as_deref() == Some(version.as_str()))
                        .then(|| date_label(&b.updated_at));
                    Some((version, date))
                });
                let ota_stale = device
                    .latest_build
                    .as_ref()
                    .and_then(|b| b.sources_stale)
                    .unwrap_or(false);
                let ota_can_rebuild = can_write && !device.allow_dynamic_measurements;
                let ota_model = device.predefined_device_name.clone();
                let ota_pk = device.id;
                let ota_device = device.device_id.clone();
                let ota_state = device.ota.clone();
                let ota_current = device.fw_version.clone();
                rsx! {
                    div { class: "flex flex-col gap-0.5",
                        match &firmware {
                            Some((class, label, date, _)) => rsx! {
                                span { class: "{class} w-fit", title: "{failure_hint}", {label.clone()} }
                                span { class: "text-xs text-gray-500", {date.clone()} }
                            },
                            None => rsx! {
                                span { class: "text-xs text-gray-500", {t!("devices-build-never")} }
                            },
                        }
                        // Running version (announce) and newest deployable build.
                        if let Some(v) = &device.fw_version {
                            span { class: "text-xs text-gray-500",
                                {t!("devices-fw-running", version : v.clone())}
                            }
                        }
                        if let Some(v) = &deployable {
                            span { class: "text-xs text-gray-500",
                                {t!("devices-fw-latest", version : v.clone())}
                            }
                        }
                        if let Some((class, label)) = &status_badge {
                            span { class: "inline-flex items-center px-2 py-0.5 rounded-full text-xs font-medium w-fit {class}",
                                {label.clone()}
                            }
                        }
                        // Active OTA deployment → live progress.
                        if let Some(st) = &ota_state {
                            span {
                                class: "text-xs font-medium text-indigo-600",
                                {ota_state_label(st)}
                            }
                        }
                        if downloadable {
                            div { class: "flex items-center gap-3",
                                button {
                                    class: "w-fit px-2 py-0.5 text-xs text-indigo-600 hover:text-indigo-700 transition-colors",
                                    r#type: "button",
                                    onclick: move |_| {
                                        let id = download_id.clone();
                                        spawn(async move {
                                            match api::builds::download(flash_pk).await {
                                                Ok(bytes) => save_blob(&format!("{id}-firmware.bin"), &bytes),
                                                Err(err) => toasts::error(err),
                                            }
                                        });
                                    },
                                    icons::Download { class: "h-3.5 w-3.5 inline mr-0.5" }
                                    {t!("builds-download")}
                                }
                                // Browser flash (Web Serial — Chromium
                                // only, the modal shows the warning
                                // otherwise).
                                // Hidden on Android: no flashing path there.
                                if flash::offered() {
                                    button {
                                        class: "w-fit px-2 py-0.5 text-xs text-emerald-700 hover:text-emerald-800 transition-colors",
                                        r#type: "button",
                                        title: t!("devices-flash-title"),
                                        onclick: move |_| {
                                            flash_target.set(Some((flash_pk, flash_id.clone(), flash_generic)));
                                        },
                                        icons::Zap { class: "h-3.5 w-3.5 inline mr-0.5" }
                                        {t!("devices-flash")}
                                    }
                                }
                            }
                        }
                        if ota_ready {
                            button {
                                class: "w-fit px-2 py-0.5 text-xs text-violet-600 hover:text-violet-700 transition-colors disabled:opacity-40 disabled:cursor-not-allowed",
                                r#type: "button",
                                // Device offline → deploy greyed (the
                                // server would queue it, but we want
                                // the explicit gesture).
                                disabled: !ota_connected,
                                title: if ota_connected {
                                    t!("devices-ota-title")
                                } else {
                                    t!("devices-ota-offline-title")
                                },
                                onclick: move |_| {
                                    ota_target.set(Some(OtaTarget {
                                        device_pk: ota_pk,
                                        device_id: ota_device.clone(),
                                        latest_build: ota_latest.clone(),
                                        device_version: ota_current.clone(),
                                        stale: ota_stale,
                                        can_rebuild: ota_can_rebuild,
                                        model: ota_model.clone(),
                                    }));
                                },
                                icons::Upload { class: "h-3.5 w-3.5 inline mr-0.5" }
                                {t!("devices-ota-deploy")}
                            }
                        }
                    }
                }
            },
        ).secondary(),
        Column::new(t!("common-actions").to_string(), move |device: &Device| {
            let pk = device.id;
            // O3: never offer a build for custom types (the back end
            // fails anyway — the firmware workspace does not
            // contain them).
            let can_rebuild = can_write && !device.allow_dynamic_measurements;
            let rebuild_pk = device.id;
            let rebuild_id = device.device_id.clone();
            let rebuild_model = device.predefined_device_name.clone();
            rsx! {
                div { class: "flex items-center gap-1.5",
                    if can_rebuild {
                        button {
                            class: "px-3 py-1 text-sm bg-amber-100 text-amber-700 rounded-lg hover:bg-amber-200 transition-colors",
                            title: t!("devices-rebuild-title"),
                            aria_label: t!("devices-rebuild"),
                            onclick: move |_| {
                                rebuild_target.set(Some((rebuild_pk, rebuild_id.clone(), rebuild_model.clone())));
                            },
                            icons::Wrench { class: "h-3.5 w-3.5 inline sm:mr-0.5" }
                            // Icon only on phones: the status column stays visible.
                            span { class: "hidden sm:inline", {t!("devices-rebuild")} }
                        }
                    }
                    button {
                        class: crate::components::ui::BTN_SECONDARY_SM,
                        onclick: move |_| selected.set(Some(pk)),
                        {t!("devices-detail")}
                    }
                }
            }
        }).actions(),
    ];

    // Selected devices among the visible rows (bulk actions).
    let bulk_devices: Vec<Device> = {
        let sel = bulk_selected.read();
        rows.iter()
            .filter(|d| sel.contains(&d.id.to_string()))
            .cloned()
            .collect()
    };
    let bulk_count = bulk_devices.len();

    // Capability filter options, read outside rsx: a `{match ..}` block with
    // nested `rsx!` arms in the markup breaks `dx fmt` (unparseable output).
    let capability_names: Vec<String> = match &*capabilities.read() {
        Some(Ok(caps)) => caps.iter().map(|cap| cap.name.clone()).collect(),
        _ => Vec::new(),
    };

    // An empty list under filters is not an empty organisation.
    let filtered = filter_type() != "all"
        || filter_status() != "all"
        || !filter_capability().trim().is_empty()
        || !search().trim().is_empty()
        || !filter_label().trim().is_empty();
    rsx! {
        ListLayout {
            title: t!("nav-devices").to_string(),
            subtitle: Some(t!("devices-subtitle").to_string()),
            // Refresh is a list action: not shown on a device detail.
            on_refresh:
            if selected().is_none() {
                Some(Callback::new(move |_| reload.with_mut(|r| *r += 1)))
            } else {
                None
            },
            // Device detail open → no "+ Register" (we do not register
            // a device from another one's page).
            can_write,
            add_label: if selected().is_none() { Some(t!("devices-register").to_string()) } else { None },
            on_add: move |_| wizard_open.set(true),
            if org::current().is_none() {
                p { class: "text-gray-500 text-center py-12", {t!("orgs-empty")} }
            } else if let Some(device_pk) = selected() {
                DeviceDetail {
                    key: "{device_pk}",
                    device_pk,
                    can_write,
                    on_back: move |_| selected.set(None),
                    on_changed: move |_| reload.with_mut(|r| *r += 1),
                }
            } else {
                // Filters (type, status, capability, search, refresh).
                FilterBar {
                    select {
                        aria_label: t!("devices-col-type"),
                        class: INPUT,
                        onchange: move |event| {
                            filter_type.set(event.value());
                            page.set(0);
                            reload.with_mut(|r| *r += 1);
                        },
                        option { value: "all", selected: filter_type() == "all",
                            {t!("devices-type-all")}
                        }
                        option {
                            value: "sensor",
                            selected: filter_type() == "sensor",
                            {t!("devices-type-sensor")}
                        }
                        option {
                            value: "actuator",
                            selected: filter_type() == "actuator",
                            {t!("devices-type-actuator")}
                        }
                        option {
                            value: "mixed",
                            selected: filter_type() == "mixed",
                            {t!("devices-type-mixed")}
                        }
                        option {
                            value: "agent",
                            selected: filter_type() == "agent",
                            {t!("agent-badge")}
                        }
                    }
                    select {
                        aria_label: t!("devices-col-status"),
                        class: INPUT,
                        onchange: move |event| {
                            filter_status.set(event.value());
                            page.set(0);
                            reload.with_mut(|r| *r += 1);
                        },
                        option { value: "all", selected: filter_status() == "all",
                            {t!("devices-status-all")}
                        }
                        option {
                            value: "true",
                            selected: filter_status() == "true",
                            {t!("devices-status-active")}
                        }
                        option {
                            value: "false",
                            selected: filter_status() == "false",
                            {t!("devices-status-inactive")}
                        }
                    }
                    if !capability_names.is_empty() {
                        select {
                            aria_label: t!("devices-capability-filter"),
                            class: INPUT,
                            onchange: move |event| {
                                filter_capability.set(event.value());
                                page.set(0);
                                reload.with_mut(|r| *r += 1);
                            },
                            option {
                                value: "",
                                selected: filter_capability().is_empty(),
                                {t!("devices-capability-all")}
                            }
                            for name in capability_names.iter() {
                                option {
                                    value: "{name}",
                                    selected: filter_capability() == *name,
                                    {name.clone()}
                                }
                            }
                        }
                    }
                    SearchInput {
                        page,
                        placeholder: t!("devices-search-placeholder").to_string(),
                        value: search,
                        on_submit: move |_| {
                            page.set(0);
                            reload.with_mut(|r| *r += 1);
                        },
                    }
                    // D42: effective label filter (inheritance included).
                    LabelFilterInput {
                        placeholder: t!("resources-label-filter-placeholder").to_string(),
                        value: filter_label,
                        on_submit: move |_| {
                            page.set(0);
                            reload.with_mut(|r| *r += 1);
                        },
                    }
                }

                if bulk_count > 0 {
                    div { class: "flex flex-wrap items-center gap-2 mb-3 px-4 py-2 bg-indigo-50 border border-indigo-200 rounded-lg text-sm",
                        span { class: "font-medium text-indigo-900",
                            {t!("devices-bulk-selected", count : bulk_count.to_string())}
                        }
                        if can_write {
                            button {
                                class: "px-3 py-1 text-sm bg-amber-100 text-amber-700 rounded-lg hover:bg-amber-200 transition-colors",
                                r#type: "button",
                                onclick: move |_| bulk_modal.set(Some(true)),
                                icons::Wrench { class: "h-3.5 w-3.5 inline mr-0.5" }
                                {t!("devices-bulk-build")}
                            }
                            button {
                                class: "px-3 py-1 text-sm bg-violet-100 text-violet-700 rounded-lg hover:bg-violet-200 transition-colors",
                                r#type: "button",
                                onclick: move |_| bulk_modal.set(Some(false)),
                                icons::Upload { class: "h-3.5 w-3.5 inline mr-0.5" }
                                {t!("devices-bulk-ota")}
                            }
                        }
                        button {
                            class: "px-3 py-1 text-sm text-gray-600 hover:text-gray-900 transition-colors",
                            r#type: "button",
                            onclick: move |_| bulk_selected.set(HashSet::new()),
                            {t!("devices-bulk-clear")}
                        }
                    }
                }

                ListStates {
                    state: list_state,
                    is_empty,
                    empty_message:
                    if filtered {
                        t!("devices-empty-filtered").to_string()
                    } else {
                        t!("devices-empty").to_string()
                    },
                    DataTable {
                        columns,
                        rows,
                        row_key: RowKey::new(|device: &Device| device.id.to_string()),
                        selected: bulk_selected,
                    }
                    ListPager { count, page }
                }

                // Registration wizard (mounted on demand:
                // the internal state resets on each opening).
                if wizard_open() {
                    crate::components::device_wizard::DeviceWizard {
                        on_close: move |_| wizard_open.set(false),
                        on_changed: move |_| reload.with_mut(|r| *r += 1),
                    }
                }

                // Bulk build / OTA confirmation (nothing starts before the
                // user confirms; building never triggers an OTA).
                if let Some(build) = bulk_modal() {
                    BulkModal {
                        is_build: build,
                        devices: bulk_devices.clone(),
                        on_close: move |_| bulk_modal.set(None),
                        on_done: move |_| reload.with_mut(|r| *r += 1),
                    }
                }

                // Rebuild of a device from the list.
                if let Some((rebuild_pk, rebuild_id, rebuild_model)) = rebuild_target() {
                    RebuildModal {
                        key: "{rebuild_id}",
                        device_pk: rebuild_pk,
                        device_id: rebuild_id,
                        model: rebuild_model,
                        on_close: move |_| rebuild_target.set(None),
                        on_launched: move |_| {
                            rebuild_target.set(None);
                            reload.with_mut(|r| *r += 1);
                        },
                    }
                }

                // Browser flash of a device from the list (Web Serial,
                // Chromium — the internal state resets on each
                // opening).
                if let Some((flash_pk, flash_id, _)) = flash_target() {
                    FlashModal {
                        key: "{flash_id}",
                        device_pk: flash_pk,
                        on_close: move |_| flash_target.set(None),
                    }
                }

                // OTA deployment of a device from the list.
                if let Some(t) = ota_target() {
                    OtaModal {
                        key: "{t.device_id}",
                        target: t,
                        on_close: move |_| ota_target.set(None),
                        // Rebuild shortcut: closes the OTA modal and
                        // opens the RebuildModal on the same device.
                        on_rebuild: move |_| {
                            if let Some(t) = ota_target() {
                                ota_target.set(None);
                                rebuild_target
                                    .set(Some((t.device_pk, t.device_id, t.model)));
                            }
                        },
                        on_launched: move |_| {
                            ota_target.set(None);
                            reload.with_mut(|r| *r += 1);
                        },
                    }
                }
            }
        }
    }
}

/// Rebuild modal: connectivity comes from the Edge references
/// (wifi_credentials / pnex_hosts) through the same pickers as the wizard —
/// no more re-entering secrets on each build, the entry is resolved on
/// submit into the `CreateBuild` payload (contract unchanged).
///
/// Debug screen: the choice (none / OLED / TFT) is made HERE, at
/// flash time — wiring fixed by the board (legend shown), applied to the
/// device (`PUT /peripherals`) right before the build if the choice changes.
/// The screen is for commissioning debug; removing it later
/// (power draw / power switch) = going through "No screen" here again.
#[component]
fn RebuildModal(
    device_pk: i64,
    device_id: String,
    model: String,
    on_close: Callback<()>,
    on_launched: Callback<()>,
) -> Element {
    // Reference entries — same pickers as the device wizard (preselection
    // of the 1st entry, inline add, delete).
    let wifi_sel = use_signal(|| None::<pnex_core::WifiCredential>);
    let host_sel = use_signal(|| None::<pnex_core::PnexHost>);
    let mut launching = use_signal(|| false);

    // Device screen state (pinout = DB read, works offline):
    // `screen_pick` outer None = not touched yet → current state kept.
    let pinout_res = use_resource(move || async move { api::pins::pinout(device_pk).await });
    let mut screen_pick = use_signal(|| None::<Option<String>>);

    // Device board data for the picker + the wiring legend.
    let board = pinout_res
        .value()
        .read()
        .as_ref()
        .and_then(|r| r.as_ref().ok())
        .and_then(|p| p.board.clone());
    let pins = pinout_res
        .value()
        .read()
        .as_ref()
        .and_then(|r| r.as_ref().ok())
        .map(|p| p.pins.clone())
        .unwrap_or_default();
    let has_screens = board.as_ref().is_some_and(|b| {
        b.peripherals
            .get("screens")
            .and_then(|s| s.as_array())
            .is_some_and(|a| !a.is_empty())
    });

    // By-value captures for the 'static spawn closure (the props
    // are still used by the rendering).
    let submit_device = device_id.clone();
    let submit = move |_| {
        // Reference resolution before the spawn — missing entry = guard
        // (theoretical: the pickers preselect).
        let Some(creds) = wifi_sel() else {
            toasts::error("devices-rebuild-incomplete");
            return;
        };
        let Some(srv) = host_sel() else {
            toasts::error("devices-rebuild-incomplete");
            return;
        };
        launching.set(true);
        let params = pnex_core::CreateBuild {
            device_id: submit_device.clone(),
            // The build references the entry's vault secret (security.md S6).
            wifi_credential_id: creds.id,
            pnex_host: srv.host,
        };
        spawn(async move {
            // 1. Screen — applied BEFORE the build if the choice changed (the
            // pins/reservations + the define depend on it). Failure = no build.
            if let Some((b, revision)) = pinout_res
                .value()
                .read()
                .as_ref()
                .and_then(|r| r.as_ref().ok())
                .and_then(|p| Some((p.board.clone()?, p.revision.clone())))
            {
                let current = board_pinout::screen_state_kind(&b);
                let effective = screen_pick().unwrap_or_else(|| current.clone());
                if effective != current {
                    if let Err(msg) =
                        board_pinout::set_screen(device_pk, &revision, effective).await
                    {
                        launching.set(false);
                        toasts::error(msg);
                        return;
                    }
                }
            }
            // 2. Build.
            match api::builds::create(params).await {
                Ok(_) => {
                    toasts::success("builds-launched");
                    on_close.call(());
                    on_launched.call(());
                }
                Err(err) => {
                    launching.set(false);
                    toasts::error(err);
                }
            }
        });
    };

    // Picker options, active according to the modal's current choice (outer
    // None = current device state kept as is).
    let mut options = board
        .as_ref()
        .map(board_pinout::screen_options)
        .unwrap_or_default();
    let current_kind = board.as_ref().and_then(board_pinout::screen_state_kind);
    let effective = screen_pick().unwrap_or_else(|| current_kind.clone());
    for o in &mut options {
        o.active = o.kind.as_ref() == effective.as_ref();
    }

    rsx! {
        Modal {
            title: t!("devices-rebuild-title"),
            max_width: "max-w-lg".to_string(),
            on_close,
            div { class: "space-y-4",
                p { class: "text-sm text-gray-600",
                    code { class: "font-medium", {device_id.clone()} }
                    " · "
                    {model.clone()}
                }
                // Same pickers as the wizard — their root carries
                // `sm:col-span-2`, harmless outside a grid.
                WifiCredentialPicker { selected: wifi_sel }
                PnexHostPicker { selected: host_sel }
                if has_screens {
                    div { class: "space-y-1",
                        span { class: "text-xs text-gray-500", {t!("board-screen-toggle")} }
                        div { class: "flex flex-wrap gap-1",
                            for opt in options {
                                button {
                                    key: "{opt.label}",
                                    class:
                                    if opt.active {
                                        "inline-flex items-center gap-1 px-3 py-1.5 rounded-lg text-xs font-medium bg-teal-600 text-white hover:bg-teal-700 disabled:opacity-50"
                                    } else {
                                        "inline-flex items-center gap-1 px-3 py-1.5 rounded-lg text-xs font-medium border border-teal-300 text-teal-700 hover:bg-teal-50 disabled:opacity-50"
                                    },
                                    disabled: launching() || opt.locked,
                                    title:
                                    if opt.locked {
                                        t!("board-screen-locked").to_string()
                                    } else {
                                        String::new()
                                    },
                                    onclick: move |_| screen_pick.set(Some(opt.kind.clone())),
                                    {opt.label.clone()}
                                }
                            }
                        }
                        if let Some((name, rows)) = board
                            .as_ref()
                            .and_then(|b| { board_pinout::screen_wiring(b, &pins, effective.as_deref()) })
                        {
                            board_pinout::ScreenWiring { name, rows }
                        }
                    }
                }
                div { class: crate::components::modal::MODAL_FOOTER,
                    button {
                        class: BTN_SECONDARY,
                        r#type: "button",
                        onclick: move |_| on_close.call(()),
                        {t!("common-cancel")}
                    }
                    button {
                        class: "px-4 py-2 bg-amber-600 text-white rounded-lg hover:bg-amber-700 transition-colors text-sm font-medium disabled:opacity-40 disabled:cursor-not-allowed",
                        r#type: "button",
                        disabled: launching(),
                        onclick: submit,
                        icons::Wrench { class: "h-4 w-4 inline mr-1" }
                        {t!("builds-submit")}
                    }
                }
            }
        }
    }
}

/// Bulk action confirmation (build or OTA): lists what will happen per
/// selected device, runs the requests one by one on confirm (never forced,
/// never chained: a build does not deploy), then reports per-device
/// results.
#[component]
fn BulkModal(
    /// true = build the selected devices, false = OTA update them.
    is_build: bool,
    devices: Vec<Device>,
    on_close: Callback<()>,
    on_done: Callback<()>,
) -> Element {
    // Plan frozen at opening: the list keeps polling underneath.
    let plans = use_signal(|| {
        devices
            .iter()
            .map(|d| {
                let plan = if is_build { build_plan(d) } else { ota_plan(d) };
                (
                    d.id,
                    d.device_id.clone(),
                    d.predefined_device_name.clone(),
                    plan,
                )
            })
            .collect::<Vec<_>>()
    });
    let mut running = use_signal(|| false);
    let mut outcomes = use_signal(Vec::<(i64, BulkOutcome)>::new);
    let wifi_sel = use_signal(|| None::<pnex_core::WifiCredential>);
    let host_sel = use_signal(|| None::<pnex_core::PnexHost>);
    let eligible = plans.read().iter().filter(|p| p.3.eligible()).count();
    let finished = !outcomes.read().is_empty() && !running();

    let submit = move |_| {
        let connectivity = if is_build {
            let (Some(creds), Some(srv)) = (wifi_sel(), host_sel()) else {
                toasts::error("devices-rebuild-incomplete");
                return;
            };
            Some((creds, srv))
        } else {
            None
        };
        running.set(true);
        let todo: Vec<(i64, String, String, BulkPlan)> = plans
            .read()
            .iter()
            .filter(|p| p.3.eligible())
            .cloned()
            .collect();
        spawn(async move {
            for (pk, device_id, _model, plan) in todo {
                let outcome = match (&connectivity, plan) {
                    (Some((creds, srv)), _) => {
                        let params = pnex_core::CreateBuild {
                            device_id,
                            wifi_credential_id: creds.id,
                            pnex_host: srv.host.clone(),
                        };
                        match api::builds::create(params).await {
                            Ok(_) => BulkOutcome::BuildQueued,
                            Err(err) => BulkOutcome::Failed(err),
                        }
                    }
                    (None, BulkPlan::Update(version)) => {
                        let body = serde_json::json!({ "version": version });
                        match api::ota::deploy(pk, body).await {
                            Ok(res) if res["pushed"] == serde_json::json!(false) => {
                                BulkOutcome::OtaQueued
                            }
                            Ok(_) => BulkOutcome::OtaStarted,
                            Err(err) => BulkOutcome::Failed(err),
                        }
                    }
                    (None, _) => continue,
                };
                outcomes.with_mut(|o| o.push((pk, outcome)));
            }
            running.set(false);
            on_done.call(());
        });
    };

    // Per-device lines, resolved outside rsx (plan or result).
    let lines: Vec<(i64, String, String, bool)> = plans
        .read()
        .iter()
        .map(|(pk, device_id, _, plan)| {
            let outcome = outcomes
                .read()
                .iter()
                .find(|(id, _)| id == pk)
                .map(|(_, o)| o.clone());
            let (text, ok) = match outcome {
                Some(BulkOutcome::BuildQueued) => (t!("devices-bulk-done-build"), true),
                Some(BulkOutcome::OtaStarted) => (t!("devices-bulk-done-ota"), true),
                Some(BulkOutcome::OtaQueued) => (t!("devices-bulk-done-ota-queued"), true),
                Some(BulkOutcome::Failed(err)) => (crate::api::error_i18n::localize(&err), false),
                None => (plan.label(), plan.eligible()),
            };
            (*pk, device_id.clone(), text, ok)
        })
        .collect();
    let title = if is_build {
        t!("devices-bulk-build-title")
    } else {
        t!("devices-bulk-ota-title")
    };
    let hint = if is_build {
        t!("devices-bulk-build-hint")
    } else {
        t!("devices-bulk-ota-hint")
    };
    let confirm_label = if running() {
        t!("common-loading")
    } else if is_build {
        t!("devices-bulk-build-confirm", count : eligible.to_string())
    } else {
        t!("devices-bulk-ota-confirm", count : eligible.to_string())
    };

    rsx! {
        Modal { title, max_width: "max-w-lg".to_string(), on_close,
            div { class: "space-y-4",
                p { class: "text-xs text-gray-500", {hint} }
                if is_build && !finished {
                    WifiCredentialPicker { selected: wifi_sel }
                    PnexHostPicker { selected: host_sel }
                }
                ul { class: "divide-y divide-gray-100 border border-gray-200 rounded-lg max-h-72 overflow-y-auto",
                    for (pk, device_id, text, ok) in lines {
                        li {
                            key: "{pk}",
                            class: "flex items-center justify-between gap-3 px-3 py-2 text-sm",
                            code { class: "font-medium", {device_id} }
                            span { class:
                                if ok {
                                    "text-xs text-gray-700"
                                } else {
                                    "text-xs text-gray-500"
                                },
                                {text}
                            }
                        }
                    }
                }
                if eligible == 0 {
                    p { class: "text-xs text-amber-600", {t!("devices-bulk-nothing")} }
                }
                div { class: crate::components::modal::MODAL_FOOTER,
                    button {
                        class: BTN_SECONDARY,
                        r#type: "button",
                        onclick: move |_| on_close.call(()),
                        {if finished { t!("common-close") } else { t!("common-cancel") }}
                    }
                    if !finished {
                        button {
                            class: BTN_PRIMARY,
                            r#type: "button",
                            disabled: running() || eligible == 0,
                            onclick: submit,
                            {confirm_label}
                        }
                    }
                }
            }
        }
    }
}
/// OTA deployment confirmation — shows WHAT is going to be deployed (target
/// build + compile date) and ONTO WHAT (version announced by the device),
/// handles the "no firmware" state (deploy greyed + rebuild shortcut) and
/// the freshness warning (`stale`: the current server embeds firmware
/// sources different from those of the build).
#[component]
fn OtaModal(
    target: OtaTarget,
    on_close: Callback<()>,
    on_rebuild: Callback<()>,
    on_launched: Callback<()>,
) -> Element {
    let mut launching = use_signal(|| false);
    let has_build = target.latest_build.is_some();
    let device_id = target.device_id.clone();
    let device_pk = target.device_pk;
    // Each build has its own version: the same version means reinstalling
    // the exact binary the device already runs (explicit force).
    let same_version = target
        .latest_build
        .as_ref()
        .map(|(v, _)| Some(v.as_str()) == target.device_version.as_deref())
        .unwrap_or(false);
    let show_rebuild = target.can_rebuild && (!has_build || target.stale);

    rsx! {
        // Modal without backdrop (EditorShell doctrine: no full-screen backdrop
        // under simple popovers/modals).
        div { class: "fixed inset-0 z-50 flex items-center justify-center pointer-events-none",
            div {
                class: "pointer-events-auto bg-white rounded-xl shadow-xl border border-gray-200 p-6 w-[26rem]",
                role: "dialog",
                aria_modal: "true",
                aria_label: t!("devices-ota-title"),
                h3 { class: "text-lg font-semibold text-gray-900 mb-2", {t!("devices-ota-title")} }
                if let Some((version, date)) = &target.latest_build {
                    p { class: "text-sm text-gray-600 mb-1",
                        {
                            t!(
                                "devices-ota-target-line", device : device_id.clone(), version : version
                                .clone()
                            )
                        }
                    }
                    if let Some(date) = date {
                        p { class: "text-xs text-gray-500 mb-1",
                            {t!("devices-ota-built", date : date.clone())}
                        }
                    }
                    if same_version {
                        p { class: "text-xs font-medium text-indigo-600 mb-1",
                            {t!("devices-ota-same")}
                        }
                    } else if target.device_version.is_none() {
                        p { class: "text-xs text-gray-500 mb-1",
                            {t!("devices-ota-unknown-current")}
                        }
                    }
                } else {
                    p { class: "text-sm text-gray-600 mb-1",
                        {t!("devices-ota-unknown-target", device : device_id.clone())}
                    }
                    p { class: "text-xs text-amber-600 mb-1", {t!("devices-ota-none")} }
                }
                if target.stale && has_build {
                    p { class: "text-xs text-amber-600 mb-1", {t!("devices-ota-stale")} }
                }
                p { class: "text-xs text-gray-500 mb-4", {t!("devices-ota-hint")} }
                div { class: "flex justify-end gap-2",
                    button {
                        class: BTN_SECONDARY_SM,
                        onclick: move |_| on_close.call(()),
                        {t!("common-cancel")}
                    }
                    if show_rebuild {
                        button {
                            class: "px-3 py-1.5 text-sm rounded-lg bg-amber-100 text-amber-700 hover:bg-amber-200",
                            onclick: move |_| on_rebuild.call(()),
                            icons::Wrench { class: "h-4 w-4 inline mr-1" }
                            {t!("devices-rebuild")}
                        }
                    }
                    button {
                        class: "px-3 py-1.5 text-sm rounded-lg bg-violet-600 text-white hover:bg-violet-700 disabled:opacity-50",
                        disabled: launching() || !has_build,
                        onclick: move |_| {
                            launching.set(true);
                            spawn(async move {
                                // Reinstalling the running version needs the
                                // force flag, else the API 409s.
                                let body = if same_version {
                                    serde_json::json!({ "force" : true })
                                } else {
                                    serde_json::json!({})
                                };
                                match api::ota::deploy(device_pk, body).await {
                                    Ok(res) => {
                                        if res["pushed"] == serde_json::json!(false) {
                                            toasts::info(t!("devices-ota-offline-queued").to_string());
                                        } else {
                                            toasts::info(t!("devices-ota-started").to_string());
                                        }
                                        on_launched.call(());
                                    }
                                    Err(err) => {
                                        toasts::error(err);
                                        launching.set(false);
                                    }
                                }
                            });
                        },
                        {
                            if launching() {
                                t!("common-loading").to_string()
                            } else {
                                t!("devices-ota-confirm").to_string()
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Firmware version status of a device (list badge): compares the version
/// the device runs (announce) with its newest deployable build.
#[derive(Clone, Copy, PartialEq)]
enum FwStatus {
    UpToDate,
    UpdateAvailable,
    Building,
    BuildFailed,
    Offline,
}

/// `None` = nothing meaningful to show (edge agent, never built, never
/// announced).
fn fw_status(device: &Device) -> Option<FwStatus> {
    if pnex_core::DeviceFamily::of(&device.predefined_device_name).is_software() {
        return None;
    }
    let build = device.latest_build.as_ref()?;
    match Some(build.build_phase.as_str()) {
        Some("queued") | Some("running") => return Some(FwStatus::Building),
        Some("failed") => return Some(FwStatus::BuildFailed),
        _ => {}
    }
    if !device.connected {
        return Some(FwStatus::Offline);
    }
    let latest = build.deployable_version.as_deref()?;
    let running = device.fw_version.as_deref()?;
    if pnex_core::fw_at_least(running, latest) {
        Some(FwStatus::UpToDate)
    } else {
        Some(FwStatus::UpdateAvailable)
    }
}

/// Badge classes + label of a [`FwStatus`] (full literal classes for the
/// Tailwind scan).
fn fw_status_badge(status: FwStatus) -> (&'static str, String) {
    match status {
        FwStatus::UpToDate => ("bg-green-100 text-green-800", t!("devices-fw-up-to-date")),
        FwStatus::UpdateAvailable => (
            "bg-violet-100 text-violet-800",
            t!("devices-fw-update-available"),
        ),
        FwStatus::Building => ("bg-amber-100 text-amber-800", t!("devices-fw-building")),
        FwStatus::BuildFailed => ("bg-red-100 text-red-800", t!("devices-fw-build-failed")),
        FwStatus::Offline => ("bg-gray-100 text-gray-600", t!("devices-fw-offline")),
    }
}

/// What a bulk action will do for one device (computed from the list
/// payload before the user confirms).
#[derive(Clone, PartialEq)]
enum BulkPlan {
    /// Build: the device gets a new firmware build.
    Build,
    /// OTA: the device will be updated to this build version.
    Update(String),
    SkipOffline,
    SkipNotReady,
    SkipUpToDate,
    SkipNoBuild,
    SkipOtaBusy,
    SkipNotBuildable,
    SkipBuilding,
}

impl BulkPlan {
    fn eligible(&self) -> bool {
        matches!(self, BulkPlan::Build | BulkPlan::Update(_))
    }

    /// Localized line (render scope only: uses `t!`).
    fn label(&self) -> String {
        match self {
            BulkPlan::Build => t!("devices-bulk-will-build"),
            BulkPlan::Update(v) => t!("devices-bulk-will-update", version: v.clone()),
            BulkPlan::SkipOffline => t!("devices-bulk-skip-offline"),
            BulkPlan::SkipNotReady => t!("devices-bulk-skip-not-ready"),
            BulkPlan::SkipUpToDate => t!("devices-bulk-skip-up-to-date"),
            BulkPlan::SkipNoBuild => t!("devices-bulk-skip-no-build"),
            BulkPlan::SkipOtaBusy => t!("devices-bulk-skip-ota-busy"),
            BulkPlan::SkipNotBuildable => t!("devices-bulk-skip-not-buildable"),
            BulkPlan::SkipBuilding => t!("devices-bulk-skip-building"),
        }
    }
}

/// Bulk build plan of one device: custom types and edge agents have no
/// firmware to build (O3/D95); a build already in flight is skipped.
fn build_plan(device: &Device) -> BulkPlan {
    if pnex_core::DeviceFamily::of(&device.predefined_device_name).is_software()
        || device.allow_dynamic_measurements
    {
        return BulkPlan::SkipNotBuildable;
    }
    let building = device.latest_build.as_ref().is_some_and(|b| {
        matches!(
            Some(b.build_phase.as_str()),
            Some("queued") | Some("running")
        )
    });
    if building {
        BulkPlan::SkipBuilding
    } else {
        BulkPlan::Build
    }
}

/// Bulk OTA plan of one device: only online, OTA-ready devices whose newest
/// deployable build is newer than the running version (never forced).
fn ota_plan(device: &Device) -> BulkPlan {
    if pnex_core::DeviceFamily::of(&device.predefined_device_name).is_software()
        || !device.ota_ready
    {
        return BulkPlan::SkipNotReady;
    }
    if device.ota.is_some() {
        return BulkPlan::SkipOtaBusy;
    }
    if !device.connected {
        return BulkPlan::SkipOffline;
    }
    let Some(latest) = device
        .latest_build
        .as_ref()
        .and_then(|b| b.deployable_version.clone())
    else {
        return BulkPlan::SkipNoBuild;
    };
    if device
        .fw_version
        .as_deref()
        .is_some_and(|running| pnex_core::fw_at_least(running, &latest))
    {
        return BulkPlan::SkipUpToDate;
    }
    BulkPlan::Update(latest)
}

/// Per-device result of a bulk action (localized at render time).
#[derive(Clone, PartialEq)]
enum BulkOutcome {
    BuildQueued,
    OtaStarted,
    OtaQueued,
    Failed(crate::api::error::ApiError),
}

/// Type badge — full literal classes (Tailwind scan).
fn type_badge(device_type: &str) -> (&'static str, String) {
    let label = match device_type {
        "sensor" => t!("devices-type-sensor"),
        "actuator" => t!("devices-type-actuator"),
        "mixed" => t!("devices-type-mixed"),
        "agent" => t!("agent-badge"),
        other => other.to_string(),
    };
    let badge = match device_type {
        "sensor" => "bg-signal-100 text-signal-800",
        "actuator" => "bg-amber-100 text-amber-800",
        "mixed" => "bg-purple-100 text-purple-800",
        "agent" => "bg-emerald-100 text-emerald-800",
        _ => "bg-gray-100 text-gray-800",
    };
    (badge, label)
}

/// Localized OTA deployment label (states = the wire strings) + progress.
fn ota_state_label(st: &pnex_core::OtaAssignmentState) -> String {
    use pnex_core::OtaPhase;
    let base: String = match st.state {
        OtaPhase::Pending => t!("devices-ota-pending").to_string(),
        OtaPhase::Downloading => match st.progress {
            Some(p) => format!("{} {p} %", t!("devices-ota-downloading")),
            None => t!("devices-ota-downloading").to_string(),
        },
        OtaPhase::Flashing => t!("devices-ota-flashing").to_string(),
        // Only active deployments are shown on a device.
        OtaPhase::Succeeded => "succeeded".to_string(),
        OtaPhase::Failed => "failed".to_string(),
    };
    if let Some(err) = &st.error {
        format!("{base} — {err}")
    } else {
        base
    }
}

/// "seen at HH:MM:SS" label (local time) under the status badge —
/// the Phase 5 liveness lease keeps this information live.
fn last_seen_label(last_seen: &Option<String>) -> Element {
    let label = match last_seen
        .as_deref()
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
    {
        Some(ts) => {
            let local = ts.with_timezone(&chrono::Local);
            format!(
                "{} {}",
                t!("devices-last-seen-at"),
                local.format("%H:%M:%S")
            )
        }
        None => t!("devices-last-seen-never"),
    };
    rsx! {
        span { class: "text-xs text-gray-500", {label} }
    }
}

#[component]
fn DeviceDetail(
    device_pk: i64,
    can_write: bool,
    on_back: Callback<()>,
    on_changed: Callback<()>,
) -> Element {
    let mut reload = use_signal(|| 0u32);
    let mut confirm_delete = use_signal(|| false);
    let mut tab = use_signal(|| "overview");

    let detail = use_resource(move || async move {
        let _ = reload();
        api::devices::detail(device_pk).await
    });

    let refresh = Callback::new(move |_: ()| {
        reload.with_mut(|r| *r += 1);
        on_changed.call(());
    });

    match &*detail.value().read() {
        Some(Ok(device)) => {
            let capabilities = device.capabilities.clone();
            let token = device.device_token.clone();
            let device_id = device.device_id.clone();
            // Edge agent (D95): no firmware, pins or provisioning secrets —
            // credentials only travel through the enrollment code.
            let is_agent = device.predefined_device_name == pnex_core::EDGE_AGENT_PREDEF;
            // Last build (Firmware column in the detail).
            let firmware_badge = device.latest_build.as_ref().map(|build| {
                let (class, label) = phase_badge(Some(build.build_phase.as_str()));
                (class, label, date_label(&build.updated_at))
            });
            // Why the last build failed (O4), under the header.
            let build_failure = device
                .latest_build
                .as_ref()
                .filter(|b| Some(b.build_phase.as_str()) == Some("failed"))
                .map(|b| (b.failure_code.clone(), b.failure_detail.clone()));
            rsx! {
                div { class: "space-y-4",
                    // Header card — identity, statuses, delete.
                    div { class: "bg-white rounded-lg border border-line",
                        div { class: "flex flex-wrap items-center gap-3 p-5",
                            // Editors' back convention (functions.rs):
                            // square ArrowLeft button + title next to it.
                            button {
                                class: "rounded-lg border border-gray-300 p-2.5 text-gray-600 hover:bg-gray-50 transition-colors",
                                title: t!("devices-back"),
                                onclick: move |_| on_back.call(()),
                                icons::ArrowLeft { class: "h-4 w-4" }
                            }
                            h2 { class: "font-mono text-lg font-semibold text-gray-900",
                                code { {device_id.clone()} }
                            }
                            if token.as_ref().is_some_and(|t| t.is_active) {
                                span { class: "inline-flex items-center rounded-full bg-green-100 px-2 py-0.5 text-xs font-medium text-green-800",
                                    {t!("devices-badge-provisioned")}
                                }
                            }
                            if let Some((class, label, date)) = &firmware_badge {
                                span { class: "{class}", {label.clone()} }
                                span { class: "text-xs text-gray-500", {date.clone()} }
                            }
                            {last_seen_label(&device.last_seen)}
                            div { class: "flex-1" }
                            if can_write {
                                button {
                                    class: "rounded-lg px-3 py-1.5 text-sm font-medium text-red-700 hover:bg-red-50 transition-colors",
                                    onclick: move |_| confirm_delete.set(true),
                                    icons::Trash2 { class: "mr-1 inline h-4 w-4" }
                                    {t!("devices-delete")}
                                }
                            }
                        }
                        // Where the device sits in the sites tree.
                        div { class: "px-5 pb-4",
                            crate::components::location_breadcrumb::LocationBreadcrumb {
                                kind: pnex_core::resources::KIND_DEVICE.to_string(),
                                id: device_pk.to_string(),
                            }
                        }
                    }
                    if let Some((code, detail)) = build_failure {
                        crate::components::build_failure::BuildFailureNote { code, detail }
                    }

                    div { class: TAB_BAR, role: "tablist",
                        for (key, label) in [
                            ("overview", t!("devices-tab-overview")),
                            ("references", t!("devices-tab-references")),
                        ]
                        {
                            button {
                                key: "{key}",
                                r#type: "button",
                                role: "tab",
                                "data-tab": "{key}",
                                class: if tab() == key { TAB_ACTIVE } else { TAB },
                                aria_selected: tab() == key,
                                onclick: move |_| tab.set(key),
                                "{label}"
                            }
                        }
                    }
                    if tab() == "references" {
                        crate::components::references::ReferencesPanel { path: format!("/api/v1/devices/{device_pk}/references") }
                    } else {
                        // Board card — SVG pinout editor (generic, profile v2)
                        // or outputs black box (predefined).
                        div { class: "bg-white rounded-lg border border-line",
                            if is_agent {
                                crate::components::agent_panel::AgentPanel { device_pk, can_write }
                            } else if device.predefined_device_name.starts_with("generic") {
                                crate::components::board_pinout_editor::BoardPinoutEditor { device_pk, can_write }
                            } else {
                                div { class: "p-6",
                                    if !capabilities.is_empty() {
                                        div { class: "mb-4",
                                            h3 { class: "mb-3 text-sm font-semibold text-gray-500",
                                                {t!("devices-capabilities")}
                                            }
                                            div { class: "flex flex-wrap gap-2",
                                                for cap in capabilities {
                                                    span {
                                                        key: "{cap.id}",
                                                        class: "rounded-full bg-gray-100 px-2.5 py-0.5 text-xs font-medium text-gray-700",
                                                        title: cap.mode.name(),
                                                        {cap.name.clone()}
                                                    }
                                                }
                                            }
                                        }
                                    }
                                    {black_box_outputs(device)}
                                }
                            }
                        }

                        // Provisioning token card (read-only).
                        if let Some(token_info) = token.as_ref().filter(|_| !is_agent) {
                            SecretCard {
                                title: t!("devices-token"),
                                hint: t!("devices-token-hint"),
                                value: token_info.token.clone(),
                                active_badge: token_info.is_active.then(|| t!("devices-token-active")),
                                created: token_info.created.as_deref().map(date_label),
                                created_label: t!("devices-token-created"),
                            }
                        }

                        // Encryption key card (read-only).
                        if let Some(enc_key) = token
                            .as_ref()
                            .filter(|_| !is_agent)
                            .map(|t| t.encryption_key.clone())
                        {
                            SecretCard {
                                title: t!("devices-encryption-key"),
                                hint: t!("devices-enckey-hint"),
                                value: enc_key,
                                active_badge: None,
                                created: None,
                                created_label: String::new(),
                            }
                        }

                        // Labels card — the single D42 label mechanism.
                        div { class: "bg-white rounded-lg border border-line",
                            div { class: "p-5 sm:p-6",
                                {
                                    rsx! {
                                        crate::components::labels_editor::LabelsEditor {
                                            key: "{device_pk}",
                                            kind: pnex_core::resources::KIND_DEVICE.to_string(),
                                            id: device_pk.to_string(),
                                            can_write,
                                            on_changed: refresh,
                                        }
                                    }
                                }
                                div { class: "mt-3",
                                    crate::components::ontology::object_link::ObjectPageLink {
                                        kind: pnex_core::resources::KIND_DEVICE.to_string(),
                                        native_id: device_pk.to_string(),
                                    }
                                }
                            }
                        }
                    }
                }

                if confirm_delete() {
                    crate::components::confirm::ConfirmDialog {
                        title: t!("devices-confirm-delete-title"),
                        message: t!("devices-confirm-delete-message"),
                        confirm_label: t!("devices-delete"),
                        on_confirm: move |_| {
                            confirm_delete.set(false);
                            let device_pk = device_pk;
                            spawn(async move {
                                match api::devices::delete(device_pk).await {
                                    Ok(()) => {
                                        toasts::success("toast-saved");
                                        // Navigation + refresh AFTER the request:
                                        // spawn is tied to the component scope — a
                                        // synchronous on_back would unmount DeviceDetail
                                        // and cancel the task (request aborted,
                                        // neither toast nor deletion).
                                        on_back.call(());
                                        on_changed.call(());
                                    }
                                    Err(err) => toasts::error(err),
                                }
                            });
                        },
                        on_cancel: move |_| confirm_delete.set(false),
                    }
                }
            }
        }
        Some(Err(err)) => rsx! {
            div { class: "bg-red-50 border border-red-200 rounded-lg p-4 text-sm text-red-700",
                {err.message.clone()}
            }
        },
        None => rsx! {
            div { class: "text-center py-12",
                Gerbe { size: 36 }
            }
        },
    }
}

/// Read-only "secret" card (provisioning token, encryption key) — value
/// masked by default, Reveal/Hide + Copy, optional badge and "created at"
/// row. Mockup look.
#[component]
fn SecretCard(
    title: String,
    hint: String,
    value: String,
    /// Optional badge (e.g. "Active" for an active token).
    active_badge: Option<String>,
    /// Optional "created at" row (already formatted, local time).
    created: Option<String>,
    created_label: String,
) -> Element {
    let mut revealed = use_signal(|| false);
    let mask = "•".repeat(28);
    rsx! {
        div { class: "bg-white rounded-lg border border-line",
            div { class: "space-y-3 p-5 sm:p-6",
                div { class: "flex flex-wrap items-center gap-2",
                    h3 { class: "text-sm font-semibold text-gray-500", "{title}" }
                    div { class: "ml-auto flex items-center gap-2",
                        span { class: "inline-flex items-center rounded-full border border-gray-200 bg-gray-50 px-2 py-0.5 text-xs font-medium text-gray-500",
                            {t!("devices-readonly-badge")}
                        }
                        if let Some(badge) = active_badge {
                            span { class: "inline-flex items-center rounded-full bg-green-100 px-2 py-0.5 text-xs font-medium text-green-800",
                                {badge}
                            }
                        }
                    }
                }
                p { class: "text-xs text-gray-500", "{hint}" }
                div { class: "flex flex-wrap items-center gap-2",
                    code { class: "min-w-0 flex-1 truncate rounded-lg border border-gray-200 bg-gray-50 px-3 py-2.5 font-mono text-sm",
                        {if revealed() { value.clone() } else { mask.clone() }}
                    }
                    button {
                        class: BTN_SECONDARY_SM,
                        onclick: move |_| revealed.toggle(),
                        {
                            if revealed() {
                                t!("devices-token-hide-btn")
                            } else {
                                t!("devices-token-reveal")
                            }
                        }
                    }
                    button {
                        class: BTN_SECONDARY_SM,
                        onclick: move |_| {
                            copy_to_clipboard(&value);
                            toasts::success(t!("toast-copied"));
                        },
                        {t!("devices-token-copy")}
                    }
                }
                if let Some(created) = created {
                    div { class: "flex items-center gap-3 border-t border-gray-100 pt-3",
                        span { class: "w-40 shrink-0 text-xs font-semibold text-gray-500",
                            {created_label}
                        }
                        span { class: "font-mono text-sm text-gray-700", {created} }
                    }
                }
            }
        }
    }
}

/// Clipboard copy — Clipboard API (secure context) with an `execCommand`
/// fallback for insecure contexts (LAN over http).
fn copy_to_clipboard(value: &str) {
    let escaped = serde_json::to_string(value).unwrap_or_else(|_| "\"\"".into());
    let js = format!(
        "(async () => {{ const s = {escaped}; \
         try {{ await navigator.clipboard.writeText(s); }} \
         catch (e) {{ const t = document.createElement('textarea'); \
         t.value = s; t.style.position = 'fixed'; t.style.opacity = '0'; \
         document.body.appendChild(t); t.select(); \
         try {{ document.execCommand('copy'); }} catch (e2) {{}} t.remove(); }} }})()"
    );
    let _ = dioxus::document::eval(&js);
}

/// Black box of predefined devices: the outputs they
/// generate, nothing configurable — simple and deterministic (user
/// decision 2026-09-20).
fn black_box_outputs(device: &pnex_core::Device) -> Element {
    if device.capabilities.is_empty() {
        return rsx! {};
    }
    rsx! {
        div { class: "space-y-2",
            h3 { class: "text-sm font-semibold text-gray-500 mb-3", {t!("blackbox-outputs-title")} }
            div { class: "rounded-lg border border-gray-800 bg-ink p-4 space-y-2",
                div { class: "flex items-center gap-2",
                    span { class: "inline-block h-2.5 w-2.5 rounded-full bg-green-500" }
                    span { class: "font-mono text-xs text-gray-500", {device.device_id.clone()} }
                }
                div { class: "flex flex-wrap gap-2",
                    for cap in &device.capabilities {
                        span {
                            key: "{cap.id}",
                            class: "inline-flex items-center gap-1 rounded-full bg-gray-800 px-2.5 py-1 text-xs font-mono text-green-400",
                            title: cap.mode.name(),
                            {cap.name.clone()}
                        }
                    }
                }
            }
        }
    }
}
