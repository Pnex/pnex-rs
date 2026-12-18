//! Media library (D21): the list, its filters and one search over names and
//! document texts. A row opens the media in the right drawer (D223); its page
//! is `/media/:id`. Uploads come from a file or the phone's camera.

use dioxus::prelude::*;
use dioxus_i18n::t;

use crate::api;
use crate::api::media::{MediaAsset, MediaFilters, MediaKind, UploadParams};
use crate::components::badges::date_label;
use crate::components::ui::{State, StateMark};
use crate::components::confirm::ConfirmDialog;
use crate::components::crud::filters::{FilterBar, LabelFilterInput, SearchInput};
use crate::components::crud::layout::ListLayout;
use crate::components::crud::pager::{ListPager, PAGE_SIZE};
use crate::components::crud::states::ListStates;
use crate::components::crud::table::{Column, DataTable, RowKey};
use crate::components::icons;
use crate::components::labels_editor::{LabelChips, LabelsEditor};
use crate::components::modal::Modal;
use crate::state::toasts;
use crate::util::{media_blob_url_tracked, sleep, trigger_download};

/// Human-readable size (B/KB/MB/GB) for the list Size column.
fn format_size(bytes: i64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// `label`: initial label filter from the URL (`/media?label=source:recorder`,
/// opened by the PNeX recorder).
#[component]
pub fn Media(label: String) -> Element {
    let mut reload = use_signal(|| 0u32);
    let mut selected = use_signal(|| None::<String>);

    let mut filter_kind = use_signal(|| "all".to_string());
    let search = use_signal(String::new);
    // D42: effective label filter ("name" or "name:value").
    let mut filter_label = use_signal(String::new);
    let mut page = use_signal(|| 0i64);
    // A label in the URL becomes the filter, also when the route changes in place.
    use_effect(use_reactive((&label,), move |(label,)| {
        filter_label.set(label);
        page.set(0);
    }));
    let mut upload_open = use_signal(|| false);
    // Camera capture in flight (detached upload) — waiting indicator.
    let mut capture_running = use_signal(crate::capture::capture_in_progress);
    // Take 360 overlay (Android) open.
    let mut take360_open = use_signal(|| false);

    let can_write = crate::state::access::can("media:write");
    crate::components::provenance::use_member_names();

    let list = use_resource(move || {
        let filters = MediaFilters {
            label: Some(filter_label().trim().to_string()),
            kinds: match filter_kind().as_str() {
                "all" => Vec::new(),
                "photo" => vec![MediaKind::Photo],
                "panorama" => vec![MediaKind::Panorama],
                "floorplan" => vec![MediaKind::Floorplan],
                "model" => vec![MediaKind::Model],
                "document" => vec![MediaKind::Document],
                "table" => vec![MediaKind::Table],
                "audio" => vec![MediaKind::Audio],
                "video" => vec![MediaKind::Video],
                "mesh" => vec![MediaKind::Mesh],
                _ => vec![MediaKind::Splat],
            },
            search: Some(search().trim().to_string()),
            limit: Some(PAGE_SIZE),
            offset: Some(page() * PAGE_SIZE),
        };
        async move {
            let _ = reload();
            api::media::list(&filters).await
        }
    });

    // Passages of the documents that match the same words (doc-search.md P1):
    // none under two characters, nor when the type filter leaves no text.
    let passages = use_resource(move || {
        let q = search().trim().to_string();
        let label = filter_label().trim().to_string();
        let (has_text, kind) = match filter_kind().as_str() {
            "all" => (true, None),
            "document" => (true, Some(MediaKind::Document)),
            "table" => (true, Some(MediaKind::Table)),
            _ => (false, None),
        };
        async move {
            let _ = reload();
            if !has_text || q.chars().count() < 2 {
                return Ok(Vec::new());
            }
            // A pause in the typing: the next keystroke drops this run.
            sleep(std::time::Duration::from_millis(250)).await;
            let label = Some(label.as_str()).filter(|l| !l.is_empty());
            api::media::search(&q, kind, Some(20), label).await
        }
    });

    // Capture result polling (500 ms — indicator reactivity): the detached
    // watcher has no valid dioxus scope (pure atomics on the capture side)
    // — the toast and refresh are emitted HERE, in a scope with context.
    use_effect(move || {
        spawn(async move {
            let mut last_seq = crate::capture::capture_state().0;
            let mut last_seq360 =
                crate::capture360::state::RESULT_SEQ.load(std::sync::atomic::Ordering::Relaxed);
            loop {
                sleep(std::time::Duration::from_millis(500)).await;
                let (seq, result) = crate::capture::capture_state();
                if seq != last_seq {
                    last_seq = seq;
                    capture_running.set(false);
                    if result == 1 {
                        toasts::success(t!("media-camera-captured"));
                    } else {
                        toasts::error(t!("media-camera-failed"));
                    }
                    reload.with_mut(|r| *r += 1);
                } else if !crate::capture::capture_in_progress() {
                    // Capture cancelled (back from the camera without a
                    // photo): no result to report, just drop the indicator.
                    let running = capture_running();
                    if running {
                        capture_running.set(false);
                    }
                }

                // Take 360: pipeline result (detached stitch + upload) —
                // same polling school, 3 codes (1 OK, 2 stitch KO, 3 upload
                // KO). THIS component closes the overlay: its internal loop
                // may be dead by then (15% frozen screen seen on device),
                // the page polling stays alive.
                let seq360 =
                    crate::capture360::state::RESULT_SEQ.load(std::sync::atomic::Ordering::Relaxed);
                if seq360 != last_seq360 {
                    last_seq360 = seq360;
                    let code = crate::capture360::state::RESULT_CODE
                        .load(std::sync::atomic::Ordering::Relaxed);
                    if code == 1 {
                        toasts::success(t!("media-take360-done"));
                    } else {
                        toasts::error(t!("media-take360-failed"));
                    }
                    take360_open.set(false);
                    reload.with_mut(|r| *r += 1);
                }
            }
        });
    });

    // Synchronous resource read (CRUD socle doctrine).
    let (list_state, is_empty, count, rows) = match &*list.value().read() {
        None => (None, false, 0, Vec::new()),
        Some(Ok(paged)) => (
            Some(Ok(())),
            paged.results.is_empty(),
            paged.count,
            paged.results.clone(),
        ),
        Some(Err(err)) => (Some(Err(err.clone())), false, 0, Vec::new()),
    };

    let (hits, hits_error) = match &*passages.value().read() {
        None => (Vec::new(), None),
        Some(Ok(hits)) => (hits.clone(), None),
        Some(Err(err)) => (Vec::new(), Some(crate::api::error_i18n::localize(err))),
    };
    let filtering = !search().trim().is_empty()
        || !filter_label().trim().is_empty()
        || filter_kind() != "all";
    // Nothing found is only said once both searches answered.
    let nothing = is_empty && hits.is_empty() && hits_error.is_none();
    let list_state = if nothing && passages.pending() {
        None
    } else {
        list_state
    };

    // No thumbnail: a whole file per row (a thumbnail endpoint would fix it).
    let columns = vec![
        Column::new(t!("media-col-name").to_string(), |asset: &MediaAsset| {
            let origin = origin_label(asset);
            rsx! {
                div { class: "flex items-start gap-3",
                    span { class: "flex h-9 w-9 shrink-0 items-center justify-center rounded-md bg-gray-100 text-slate",
                        {kind_icon(asset.media_kind(), "h-4 w-4")}
                    }
                    div { class: "min-w-0",
                        p { class: "line-clamp-2 font-medium text-ink wrap-anywhere",
                            {asset.name.clone()}
                        }
                        if let Some(origin) = origin {
                            p { class: "text-xs text-slate wrap-anywhere", {origin} }
                        }
                        LabelChips { labels: asset.labels.clone() }
                    }
                }
            }
        })
        .with_td_class("whitespace-normal"),
        Column::new(t!("media-col-type").to_string(), |asset: &MediaAsset| {
            rsx! { {kind_label(asset)} }
        })
        .with_td_class("text-slate"),
        Column::new(
            t!("media-analysis-title").to_string(),
            |asset: &MediaAsset| {
                rsx! { AnalysisMark { state: asset.analysis_state } }
            },
        )
        .secondary(),
        Column::new(
            t!("media-col-versions").to_string(),
            |asset: &MediaAsset| {
                rsx! { "{asset.versions_count}" }
            },
        )
        .with_td_class("text-slate tabular-nums")
        .secondary(),
        Column::new(t!("media-col-updated").to_string(), |asset: &MediaAsset| {
            rsx! { {date_label(&asset.updated_at)} }
        })
        .with_td_class("whitespace-nowrap text-slate")
        .secondary(),
    ];

    rsx! {
        ListLayout {
            title: t!("media-title").to_string(),
            subtitle: Some(t!("media-subtitle").to_string()),
            on_refresh: move |_| reload.with_mut(|r| *r += 1),
            can_write,
            add_label: Some(t!("media-upload").to_string()),
            on_add: move |_| upload_open.set(true),
            // Multi-button header (camera capture, take360) — socle actions
            // slot; upload stays the primary "add" button.
            actions: rsx! {
                // Camera upload in flight: waiting indicator (the detached
                // watcher cannot touch the UI itself).
                if capture_running() {
                    div { class: "flex items-center gap-2 text-sm text-gray-600",
                        Gerbe { size: 18 }
                        {t!("media-upload-progress")}
                    }
                }
                // Native Android capture (system camera intent) — button
                // rendered outside wasm only.
                if !cfg!(target_arch = "wasm32") {
                    button {
                        class: "px-4 py-2 bg-gray-700 text-white rounded-lg hover:bg-gray-800 transition-colors text-sm font-medium",
                        onclick: move |_| {
                            let msgs = crate::capture::CaptureMessages {
                                launched: t!("media-camera-launched"),
                                captured: t!("media-camera-captured"),
                                failed: t!("media-camera-failed"),
                                permission_denied: t!("media-camera-permission-denied"),
                            };
                            if crate::capture::capture_and_upload(msgs) {
                                capture_running.set(true);
                            } else {
                                toasts::error(t!("media-camera-failed"));
                            }
                        },
                        icons::Camera { class: "h-4 w-4 inline mr-1" }
                        {t!("media-camera")}
                    }
                }
                // Take 360: guided panorama capture, Android + owner/admin
                // (getUserMedia preview + on-device stitching — cf.
                // capture360/).
                if cfg!(target_os = "android") && can_write {
                    button {
                        class: "px-4 py-2 bg-gray-700 text-white rounded-lg hover:bg-gray-800 transition-colors text-sm font-medium",
                        disabled: capture_running(),
                        onclick: move |_| take360_open.set(true),
                        icons::RefreshCw { class: "h-4 w-4 inline mr-1" }
                        {t!("media-take360")}
                    }
                }
            },
            // Filters: kind + search + label (D42). The SearchInput switch
            // makes filtering live as you type (canonical socle behavior —
            // the old onchange only filtered on blur/Enter).
            FilterBar {
                select {
                    aria_label: t!("media-col-type"),
                    class: INPUT,
                    value: "{filter_kind}",
                    onchange: move |evt| {
                        filter_kind.set(evt.value());
                        page.set(0);
                    },
                    option { value: "all", {t!("media-filter-all")} }
                    option { value: "photo", {t!("media-kind-photo")} }
                    option { value: "panorama", {t!("media-kind-panorama")} }
                    option { value: "splat", {t!("media-kind-splat")} }
                    option { value: "floorplan", {t!("media-kind-floorplan")} }
                    option { value: "model", {t!("media-kind-model")} }
                    option { value: "document", {t!("media-kind-document")} }
                    option { value: "table", {t!("media-kind-table")} }
                    option { value: "audio", {t!("media-kind-audio")} }
                    option { value: "video", {t!("media-kind-video")} }
                    option { value: "mesh", {t!("media-kind-mesh")} }
                }
                SearchInput {
                    page,
                    placeholder: t!("media-search-placeholder").to_string(),
                    value: search,
                    on_submit: move |_| {
                        page.set(0);
                    },
                }
                // D42: effective label filter (inheritance included).
                LabelFilterInput {
                    placeholder: t!("resources-label-filter-placeholder").to_string(),
                    value: filter_label,
                    on_submit: move |_| {
                        page.set(0);
                    },
                }
            }

            ListStates {
                state: list_state,
                is_empty: nothing,
                empty_message:
                if filtering {
                    t!("media-search-empty").to_string()
                } else {
                    t!("media-empty-title").to_string()
                },
                empty_icon: rsx! {
                    icons::Image { class: "h-5 w-5" }
                },
                empty_detail: (!filtering).then(|| rsx! {
                    p { {t!("media-empty-message")} }
                }),
                div { class: "space-y-6",
                    if !is_empty {
                        div { class: "space-y-4",
                            DataTable {
                                columns,
                                rows,
                                row_key: RowKey::new(|asset: &MediaAsset| asset.id.clone()),
                                active: selected(),
                                on_row_click: Callback::new(move |id: String| selected.set(Some(id))),
                            }
                            ListPager { count, page }
                        }
                    }
                    if let Some(err) = hits_error {
                        p { class: "text-sm text-alarm", role: "alert", "{err}" }
                    }
                    if !hits.is_empty() {
                        section {
                            h2 { class: "mb-2 text-base font-semibold text-ink",
                                {t!("media-passages")}
                            }
                            div { class: "divide-y divide-line rounded-lg border border-line bg-surface",
                                for hit in hits {
                                    DocHitRow {
                                        key: "{hit.chunk_id}",
                                        hit,
                                        on_open: move |id: String| selected.set(Some(id)),
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        if let Some(id) = selected() {
            MediaDetail {
                key: "detail-{id}",
                asset_id: id,
                on_close: move |_| selected.set(None),
                on_changed: move |_| reload.with_mut(|r| *r += 1),
            }
        }

        // Upload modal (mounted on demand: fresh state on every open —
        // device_wizard school).
        if upload_open() {
            UploadModal {
                key: "upload-{upload_open()}",
                on_close: move |_| upload_open.set(false),
                on_uploaded: move |_| {
                    upload_open.set(false);
                    reload.with_mut(|r| *r += 1);
                },
            }
        }

        // Take 360 overlay (mounted on demand: fresh state on every
        // open — device_wizard school; desktop stub is a no-op).
        if take360_open() {
            crate::capture360::overlay::Take360Overlay {
                key: "take360-{take360_open()}",
                on_close: move |_| take360_open.set(false),
                on_uploaded: move |_| {
                    take360_open.set(false);
                    reload.with_mut(|r| *r += 1);
                },
            }
        }
    }
}

/// State of the analyses of a row; nothing while none ran.
#[component]
fn AnalysisMark(state: Option<pnex_core::media_analysis::AnalysisState>) -> Element {
    use pnex_core::media_analysis::AnalysisState as A;
    let (mark, label) = match state {
        None => return rsx! {},
        Some(A::Queued | A::Running) => (State::Idle, t!("media-analysis-state-busy")),
        Some(A::Done) => (State::Ok, t!("media-analysis-state-done")),
        Some(A::Failed) => (State::Alarm, t!("media-analysis-state-failed")),
    };
    rsx! {
        StateMark { state: mark, label }
    }
}

/// One document search hit — asset name (opens the detail), filename,
/// page or heading, and the snippet with matches highlighted as `<mark>`
/// text nodes (never raw HTML: the content is user data).
#[component]
fn DocHitRow(hit: api::media::SearchHit, on_open: Callback<String>) -> Element {
    let parts = snippet_parts(&hit.snippet);
    let asset_id = hit.asset_id.clone();
    rsx! {
        button {
            class: "block w-full px-4 py-3 text-left hover:bg-gray-50",
            r#type: "button",
            onclick: move |_| on_open.call(asset_id.clone()),
            div { class: "flex flex-wrap items-baseline gap-x-2 text-sm",
                span { class: "font-medium text-signal-700", "{hit.asset_name}" }
                span { class: "text-gray-500", "{hit.filename}" }
                if let Some(heading) = hit.heading.clone() {
                    span { class: "text-gray-500", "· {heading}" }
                } else if let Some(n) = hit.page {
                    span { class: "text-gray-500", {t!("media-doc-search-page", n : n)} }
                }
            }
            p { class: "mt-1 text-sm text-gray-700",
                for (text, highlighted) in parts {
                    if highlighted {
                        mark { class: "rounded-md bg-yellow-100 px-0.5 text-gray-900",
                            "{text}"
                        }
                    } else {
                        span { "{text}" }
                    }
                }
            }
        }
    }
}

mod analyses;
mod detail;
mod preview;
pub(crate) mod review;
mod upload;
mod util;
mod version_diff;

pub use detail::MediaSheet;
pub use review::MediaReview;

use crate::components::gerbe::Gerbe;
use crate::components::ui::INPUT;
use detail::MediaDetail;
use preview::MediaPreview;
use upload::UploadModal;
use util::*;
