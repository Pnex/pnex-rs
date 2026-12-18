//! Streams page (media.md §3.4, P2.13): the org's captured audio
//! streams — D14 list with capture state, create / edit (URL, vault
//! secret, transcription profile, retention, TDM check), enable, delete.
//! The server enforces roles; the UI hides writes from viewers.

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::media_ingest::{CaptureState, MediaStream, MediaStreamInput};

use crate::api;
use crate::api::resources::LabelSet;
use crate::components::confirm::ConfirmDialog;
use crate::components::crud::filters::{FilterBar, LabelFilterInput, SearchInput};
use crate::components::crud::layout::{ListLayout, DANGER_BTN};
use crate::components::crud::pager::{ListPager, PAGE_SIZE};
use crate::components::crud::states::ListStates;
use crate::components::crud::table::{ACTIONS_TD_CLASS, ACTIONS_TH_CLASS};
use crate::components::icons;
use crate::components::labels_editor::{use_row_labels, LabelChips, LabelsButton};
use crate::components::manifest::{ManifestDrawer, ManifestIcon};
use crate::state::{org, toasts};

mod form;
mod models;
mod ranges;
mod recordings;
mod review;
mod segments;
mod taxonomies;
mod test;
mod transcripts;

pub use review::StreamReview;

use form::StreamFormModal;
use models::ModelsTab;
pub(crate) use ranges::origin_label;
use ranges::RangesTab;
use recordings::RecordingsDialog;
use segments::SegmentsDialog;
use taxonomies::TaxonomiesTab;
use test::StreamTestDialog;
use transcripts::TranscriptsTab;

/// Tabs of the page.
#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Streams,
    Transcripts,
    Models,
    Taxonomies,
    Ranges,
}

use crate::components::ui::{TAB, TAB_ACTIVE, TAB_BAR};

/// Which modal is open.
#[derive(Clone, PartialEq)]
enum Dialog {
    Create,
    Edit(MediaStream),
    Delete(MediaStream),
    Segments(MediaStream),
    Manifest(String),
    Recordings(MediaStream),
    Test(MediaStream),
}

#[component]
pub fn Streams() -> Element {
    let mut page = use_signal(|| 0i64);
    // D218: label filter of the Streams tab ("name" or "name:value").
    let filter_label = use_signal(String::new);
    let filter_search = use_signal(String::new);
    let mut reload = use_signal(|| 0u32);
    let mut dialog = use_signal(|| None::<Dialog>);
    let mut tab = use_signal(|| Tab::Streams);
    let mut importing = use_signal(|| false);
    let mut creating_taxonomy = use_signal(|| false);
    let mut creating_range = use_signal(|| false);
    let can_write = crate::state::access::can("media:write");

    let streams = use_resource(move || {
        let offset = page() * PAGE_SIZE;
        let (search, label) = (filter_search(), filter_label());
        async move {
            let _ = reload();
            let _ = org::ORG.read();
            api::media_streams::list_filtered(
                Some(PAGE_SIZE),
                Some(offset),
                Some(&search),
                Some(&label),
            )
            .await
        }
    });

    // D218: own labels of the page rows, one batch per list (re)load.
    let row_labels = use_row_labels(
        pnex_core::resources::KIND_MEDIA_STREAM,
        move || match &*streams.value().read() {
            Some(Ok(p)) => p.results.iter().map(|s| s.id.to_string()).collect(),
            _ => Vec::new(),
        },
    );

    // The label filter only applies to the Streams tab.
    let label_filter = (tab() == Tab::Streams).then(|| {
        rsx! {
            FilterBar {
                SearchInput {
                    placeholder: t!("common-search-name").to_string(),
                    value: filter_search,
                    on_submit: move |_| {
                        page.set(0);
                        reload.with_mut(|r| *r += 1);
                    },
                }
                LabelFilterInput {
                    placeholder: t!("resources-label-filter-placeholder").to_string(),
                    value: filter_label,
                    on_submit: move |_| {
                        page.set(0);
                        reload.with_mut(|r| *r += 1);
                    },
                }
            }
        }
    });

    // The other tabs pick among every stream, not the current page (O64).
    let all_streams = use_resource(move || async move {
        let _ = reload();
        let _ = org::ORG.read();
        api::media_streams::list_all().await.unwrap_or_default()
    });
    let choices = all_streams.value().read().clone().unwrap_or_default();

    let (list_state, is_empty, count, rows) = match &*streams.value().read() {
        None => (None, false, 0, Vec::new()),
        Some(Ok(p)) => (
            Some(Ok(())),
            p.results.is_empty(),
            p.count,
            p.results.clone(),
        ),
        Some(Err(err)) => (Some(Err(err.clone())), false, 0, Vec::new()),
    };

    rsx! {
        ListLayout {
            title: t!("streams-title").to_string(),
            subtitle: Some(t!("streams-subtitle").to_string()),
            on_refresh: move |_| reload.with_mut(|r| *r += 1),
            can_write,
            add_label: match tab() {
                Tab::Streams => Some(t!("streams-add").to_string()),
                Tab::Models => Some(t!("asr-models-import").to_string()),
                Tab::Taxonomies => Some(t!("taxonomies-add").to_string()),
                Tab::Ranges => Some(t!("ranges-add").to_string()),
                Tab::Transcripts => None,
            },
            on_add: move |_| match tab() {
                Tab::Streams => dialog.set(Some(Dialog::Create)),
                Tab::Models => importing.set(true),
                Tab::Taxonomies => creating_taxonomy.set(true),
                Tab::Ranges => creating_range.set(true),
                Tab::Transcripts => {}
            },
            tabs: rsx! {
                div { class: TAB_BAR, role: "tablist",
                    for (t, label) in [
                        (Tab::Streams, t!("streams-tab-streams")),
                        (Tab::Transcripts, t!("streams-tab-transcripts")),
                        (Tab::Models, t!("streams-tab-models")),
                        (Tab::Taxonomies, t!("streams-tab-taxonomies")),
                        (Tab::Ranges, t!("streams-tab-ranges")),
                    ]
                    {
                        button {
                            class: if tab() == t { TAB_ACTIVE } else { TAB },
                            r#type: "button",
                            role: "tab",
                            aria_selected: tab() == t,
                            onclick: move |_| tab.set(t),
                            {label}
                        }
                    }
                }
            },
            filters: label_filter,
            if tab() == Tab::Transcripts {
                TranscriptsTab { streams: choices.clone(), reload }
            }
            if tab() == Tab::Models {
                ModelsTab { can_write, reload, importing }
            }
            if tab() == Tab::Taxonomies {
                TaxonomiesTab { can_write, reload, creating: creating_taxonomy }
            }
            if tab() == Tab::Ranges {
                RangesTab {
                    streams: choices.clone(),
                    can_write,
                    reload,
                    creating: creating_range,
                }
            }
            if tab() == Tab::Streams {
                ListStates {
                    state: list_state,
                    is_empty,
                    empty_message: t!("streams-empty-title").to_string(),
                    empty_icon: rsx! {
                        icons::Radio { class: "h-8 w-8 text-gray-500" }
                    },
                    empty_detail: rsx! {
                        p { class: "text-gray-600 mt-2 max-w-xl mx-auto", {t!("streams-empty-message")} }
                    },
                    div { class: "space-y-4",
                        div { class: "overflow-x-auto rounded-lg border border-line bg-surface",
                            table { class: "min-w-full divide-y divide-gray-200 text-sm",
                                thead { class: "bg-gray-50",
                                    tr {
                                        th { class: "th", {t!("streams-col-name")} }
                                        th { class: "th hidden md:table-cell",
                                            {t!("streams-col-kind")}
                                        }
                                        th { class: "th", {t!("streams-col-capture")} }
                                        th { class: "th hidden md:table-cell",
                                            {t!("streams-col-retention")}
                                        }
                                        th { class: "th {ACTIONS_TH_CLASS}" }
                                    }
                                }
                                tbody { class: "divide-y divide-gray-100",
                                    for s in rows {
                                        StreamRow {
                                            key: "{s.id}",
                                            labels: row_labels.get(&s.id.to_string()).cloned().unwrap_or_default(),
                                            stream: s.clone(),
                                            can_write,
                                            on_action: move |d: Dialog| dialog.set(Some(d)),
                                            on_changed: move |_| reload.with_mut(|r| *r += 1),
                                        }
                                    }
                                }
                            }
                        }
                        ListPager { count, page }
                    }
                }
            }
        }
        match dialog() {
            Some(Dialog::Create) => rsx! {
                StreamFormModal {
                    existing: None,
                    on_close: move |_| dialog.set(None),
                    on_saved: move |_| {
                        dialog.set(None);
                        reload.with_mut(|r| *r += 1);
                    },
                }
            },
            Some(Dialog::Edit(s)) => rsx! {
                StreamFormModal {
                    key: "edit-{s.id}",
                    existing: Some(s.clone()),
                    on_close: move |_| dialog.set(None),
                    on_saved: move |_| {
                        dialog.set(None);
                        reload.with_mut(|r| *r += 1);
                    },
                }
            },
            Some(Dialog::Test(s)) => rsx! {
                StreamTestDialog {
                    key: "test-{s.id}",
                    stream: s.clone(),
                    on_close: move |_| dialog.set(None),
                }
            },
            // Outside the table: its actions cell is sticky.
            Some(Dialog::Manifest(id)) => rsx! {
                ManifestDrawer { kind: "MediaStream", id, on_close: move |_| dialog.set(None) }
            },
            Some(Dialog::Segments(s)) => rsx! {
                SegmentsDialog {
                    key: "segments-{s.id}",
                    stream: s.clone(),
                    can_write,
                    on_close: move |_| dialog.set(None),
                }
            },
            Some(Dialog::Recordings(s)) => rsx! {
                RecordingsDialog {
                    key: "recordings-{s.id}",
                    stream: s.clone(),
                    on_close: move |_| dialog.set(None),
                }
            },
            Some(Dialog::Delete(s)) => rsx! {
                ConfirmDialog {
                    title: t!("streams-delete-title"),
                    message: t!("streams-delete-message", name : s.name.clone()),
                    confirm_label: t!("streams-delete-confirm"),
                    on_confirm: {
                        let id = s.id.clone();
                        move |_| {
                            let id = id.clone();
                            dialog.set(None);
                            let done = t!("streams-deleted").to_string();
                            spawn(async move {
                                match api::media_streams::delete(&id).await {
                                    Ok(_) => {
                                        toasts::success(done);
                                        reload.with_mut(|r| *r += 1);
                                    }
                                    Err(err) => toasts::error(err),
                                }
                            });
                        }
                    },
                    on_cancel: move |_| dialog.set(None),
                }
            },
            None => rsx! {},
        }
    }
}

/// Capture failure code (`media_streams.capture_error`) → sentence;
/// unknown codes stay verbatim.
pub(super) fn capture_error_label(code: &str) -> String {
    match code {
        "unreachable" => t!("streams-error-unreachable").to_string(),
        "format-unsupported" => t!("streams-error-format-unsupported").to_string(),
        "encrypted" => t!("streams-error-encrypted").to_string(),
        "too-large" => t!("streams-error-too-large").to_string(),
        "stalled" => t!("streams-error-stalled").to_string(),
        "decoder-failed" => t!("streams-error-decoder-failed").to_string(),
        "decoder-missing" => t!("streams-error-decoder-missing").to_string(),
        "secret-unreadable" => t!("streams-error-secret-unreadable").to_string(),
        "store-failed" => t!("streams-error-store-failed").to_string(),
        "device-offline" => t!("streams-error-device-offline").to_string(),
        other => other.to_string(),
    }
}

/// `12 s`, `4 min`, `3 h`.
fn short_duration(secs: i64) -> String {
    match secs {
        s if s < 120 => format!("{s} s"),
        s if s < 7200 => format!("{} min", s / 60),
        s => format!("{} h", s / 3600),
    }
}

/// Badge of the capture state (disabled streams read « off »).
fn capture_badge(s: &MediaStream) -> (&'static str, String) {
    if !s.enabled {
        return (
            "bg-gray-100 text-gray-700",
            t!("streams-state-off").to_string(),
        );
    }
    match s.capture_state {
        CaptureState::Running => (
            "bg-emerald-100 text-emerald-800",
            t!("streams-state-running").to_string(),
        ),
        CaptureState::Starting => (
            "bg-signal-100 text-signal-800",
            t!("streams-state-starting").to_string(),
        ),
        CaptureState::Backoff => (
            "bg-amber-100 text-amber-800",
            t!("streams-state-backoff").to_string(),
        ),
        CaptureState::Stopped => (
            "bg-gray-100 text-gray-700",
            t!("streams-state-stopped").to_string(),
        ),
    }
}

#[component]
fn StreamRow(
    stream: MediaStream,
    /// D218: own labels of the stream.
    labels: LabelSet,
    can_write: bool,
    on_action: Callback<Dialog>,
    on_changed: Callback<()>,
) -> Element {
    let (badge_class, badge_label) = capture_badge(&stream);
    let mut busy = use_signal(|| false);
    let toggle = {
        let id = stream.id.clone();
        let enabled = stream.enabled;
        move |_| {
            let id = id.clone();
            busy.set(true);
            spawn(async move {
                let input = MediaStreamInput {
                    enabled: Some(!enabled),
                    ..Default::default()
                };
                let result = api::media_streams::update(&id, &input).await;
                busy.set(false);
                match result {
                    Ok(_) => on_changed.call(()),
                    Err(err) => toasts::error(err),
                }
            });
        }
    };
    let s_edit = stream.clone();
    let s_delete = stream.clone();
    let s_segments = stream.clone();
    let s_id = stream.id.to_string();
    let s_recordings = stream.clone();
    let has_video = stream.tracks.has_video();
    let s_test = stream.clone();
    let on_box = stream.capture_on.starts_with("device:");
    let health_line = stream.health.as_ref().map(|h| {
        let gap = short_duration(h.gap_secs);
        let lag = short_duration(h.lag_secs);
        let coverage = format!("{:.0}", h.coverage * 100.0);
        t!("streams-health", gap: gap, lag: lag, coverage: coverage).to_string()
    });
    rsx! {
        tr { class: "group hover:bg-gray-50",
            td { class: "td",
                p { class: "font-medium text-gray-900", "{stream.name}" }
                p { class: "text-xs text-gray-500 font-mono", "{stream.slug}" }
                LabelChips { labels }
                if let Some(name) = stream.capture_device.as_deref() {
                    p { class: "text-xs text-gray-500", {t!("streams-captured-by", name : name)} }
                }
                if stream.tdm_checked_at.is_none() {
                    p { class: "text-xs text-amber-700 mt-0.5", {t!("streams-tdm-unchecked")} }
                }
            }
            td { class: "td hidden text-gray-600 md:table-cell", {stream.kind.wire()} }
            td { class: "td",
                span { class: "inline-flex px-2 py-0.5 rounded-md text-xs font-medium {badge_class}",
                    {badge_label}
                }
                if let Some(err) = stream.capture_error.as_deref() {
                    p { class: "text-xs text-red-700 mt-0.5 break-words",
                        {capture_error_label(err)}
                    }
                }
                if let Some(health) = health_line {
                    p { class: "text-xs text-gray-500 mt-0.5", "{health}" }
                }
            }
            td { class: "td hidden text-gray-600 md:table-cell",
                {form::retention_label(&stream.audio_retention)}
            }
            td { class: "td {ACTIONS_TD_CLASS}",
                div { class: "flex justify-end gap-2",
                    ManifestIcon { on_open: move |_| on_action.call(Dialog::Manifest(s_id.clone())) }
                    button {
                        class: "px-2 py-1 text-xs border border-gray-300 rounded-lg hover:bg-gray-50",
                        r#type: "button",
                        onclick: move |_| on_action.call(Dialog::Segments(s_segments.clone())),
                        {t!("streams-segments")}
                    }
                    Link {
                        class: "px-2 py-1 text-xs border border-gray-300 rounded-lg hover:bg-gray-50",
                        "data-testid": "stream-review",
                        to: crate::app::Route::StreamReview {
                            id: stream.id.to_string(),
                        },
                        {t!("streams-review")}
                    }
                    if has_video {
                        button {
                            class: "px-2 py-1 text-xs border border-gray-300 rounded-lg hover:bg-gray-50",
                            r#type: "button",
                            onclick: move |_| on_action.call(Dialog::Recordings(s_recordings.clone())),
                            {t!("streams-recordings")}
                        }
                    }
                    LabelsButton {
                        kind: pnex_core::resources::KIND_MEDIA_STREAM.to_string(),
                        id: stream.id.to_string(),
                        can_write,
                        on_changed: move |_| on_changed.call(()),
                    }
                    // The URL test runs on the server, never on a box.
                    if can_write && !on_box {
                        button {
                            class: "px-2 py-1 text-xs border border-gray-300 rounded-lg hover:bg-gray-50",
                            r#type: "button",
                            onclick: move |_| on_action.call(Dialog::Test(s_test.clone())),
                            {t!("streams-test")}
                        }
                    }
                    if can_write {
                        button {
                            class: "px-2 py-1 text-xs border border-gray-300 rounded-lg hover:bg-gray-50 disabled:opacity-40",
                            r#type: "button",
                            disabled: busy(),
                            onclick: toggle,
                            if stream.enabled {
                                {t!("streams-disable")}
                            } else {
                                {t!("streams-enable")}
                            }
                        }
                        button {
                            class: "px-2 py-1 text-xs border border-gray-300 rounded-lg hover:bg-gray-50",
                            r#type: "button",
                            onclick: move |_| on_action.call(Dialog::Edit(s_edit.clone())),
                            {t!("streams-edit")}
                        }
                        button {
                            class: DANGER_BTN,
                            r#type: "button",
                            onclick: move |_| on_action.call(Dialog::Delete(s_delete.clone())),
                            {t!("streams-delete")}
                        }
                    }
                }
            }
        }
    }
}
