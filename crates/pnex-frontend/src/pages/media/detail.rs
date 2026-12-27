//! One media asset, in two places: the drawer of the library (tabs) and its
//! own page (content first, panels in the drawer). Both show the same panes.

use super::*;
use crate::app::Route;
use crate::components::editor_shell::{EditorShell, EditorStatus, StatusTone};
use crate::components::gerbe::Gerbe;
use crate::components::side_drawer::SideDrawer;
use crate::components::ui::{
    BTN_DANGER, BTN_PRIMARY_SM, BTN_SECONDARY_SM, FIELD_ERROR, TAB, TAB_ACTIVE, TAB_BAR,
};

#[derive(Clone, Copy, PartialEq)]
enum Pane {
    Preview,
    Analyses,
    Versions,
    Info,
}

impl Pane {
    fn label(self) -> String {
        match self {
            Self::Preview => t!("media-pane-preview"),
            Self::Analyses => t!("media-analysis-title"),
            Self::Versions => t!("media-versions"),
            Self::Info => t!("media-pane-info"),
        }
        .to_string()
    }
}

/// Page of one media (`/media/:id`).
#[component]
pub fn MediaSheet(id: String) -> Element {
    let navigator = use_navigator();
    rsx! {
        MediaDetail {
            key: "{id}",
            asset_id: id,
            sheet: true,
            on_close: move |_| {
                navigator
                    .push(Route::Media {
                        label: String::new(),
                    });
            },
            on_changed: move |_| {},
        }
    }
}

/// `sheet`: the full page, else the drawer over the library.
#[component]
pub(super) fn MediaDetail(
    asset_id: String,
    #[props(default)] sheet: bool,
    on_close: Callback<()>,
    on_changed: Callback<()>,
) -> Element {
    let can_write = crate::state::access::can("media:write");
    crate::components::provenance::use_member_names();
    let mut reload = use_signal(|| 0u32);
    let mut detail = use_signal(|| None::<MediaAsset>);
    let mut error = use_signal(String::new);
    // Version opened instead of the active one (read only).
    let mut viewing = use_signal(|| None::<i64>);
    // Tab of the drawer, or panel open over the page (`Preview` = none).
    let mut pane = use_signal(|| Pane::Preview);
    let mut delete_open = use_signal(|| false);
    let mut downloading = use_signal(|| false);
    // Server HD stitch running for this asset (Take 360).
    let mut hd_running = use_signal(|| false);

    let id = asset_id.clone();
    use_resource(move || {
        let id = id.clone();
        async move {
            let _ = reload();
            match api::media::detail(&id).await {
                Ok(asset) => detail.set(Some(asset)),
                Err(err) => error.set(crate::api::error_i18n::localize(&err)),
            }
        }
    });
    let id = asset_id.clone();
    let versions = use_resource(move || {
        let id = id.clone();
        async move {
            let _ = reload();
            api::media::versions(&id).await
        }
    });

    // Take 360: the panorama shown first is the fast render of the phone
    // while the server stitches the HD one for several minutes. The server is
    // polled, so it survives an app restart. No reactive read here: the reload
    // of a success would restart the loop. "No job" is tolerated ~40 s, the
    // pictures may still be on their way. The task ends with the component.
    let id = asset_id.clone();
    use_effect(move || {
        let id = id.clone();
        spawn(async move {
            const POLL_SECS: u64 = 4;
            const GRACE_TRIES: usize = 10;
            const MAX_TRIES: usize = 450; // ~30 min
            let mut grace = 0usize;
            let mut saw_running = false;
            for _ in 0..MAX_TRIES {
                match api::stitch_jobs::latest_for_asset(&id).await {
                    Ok(Some(job)) => match job.state.as_str() {
                        "queued" | "running" => {
                            saw_running = true;
                            hd_running.set(true);
                        }
                        "succeeded" => {
                            hd_running.set(false);
                            // An old HD version says nothing again.
                            if saw_running {
                                toasts::success(t!("media-stitch-hd-done"));
                                reload.with_mut(|r| *r += 1);
                            }
                            return;
                        }
                        "failed" => {
                            hd_running.set(false);
                            if saw_running {
                                let msg = match job.error {
                                    Some(e) if !e.is_empty() => {
                                        format!("{} : {e}", t!("media-stitch-hd-failed"))
                                    }
                                    _ => t!("media-stitch-hd-failed").to_string(),
                                };
                                toasts::error(msg);
                            }
                            return;
                        }
                        _ => return,
                    },
                    Ok(None) => {
                        grace += 1;
                        if grace >= GRACE_TRIES {
                            return;
                        }
                    }
                    Err(_) => {}
                }
                sleep(std::time::Duration::from_secs(POLL_SECS)).await;
            }
        });
    });

    let (rows, versions_error) = match &*versions.value().read() {
        Some(Ok(rows)) => (rows.clone(), None),
        Some(Err(err)) => (Vec::new(), Some(crate::api::error_i18n::localize(err))),
        None => (Vec::new(), None),
    };

    let Some(asset) = detail() else {
        let body = if error().is_empty() {
            rsx! {
                div { class: "flex justify-center py-12",
                    Gerbe { size: 36 }
                }
            }
        } else {
            rsx! {
                p { class: "{FIELD_ERROR} p-4", role: "alert", "{error}" }
            }
        };
        return if sheet {
            rsx! {
                EditorShell {
                    on_back: on_close,
                    title: "…",
                    status: EditorStatus::new(StatusTone::Slate, t!("media-review-status-loading")),
                    actions: rsx! {},
                    canvas: body,
                }
            }
        } else {
            rsx! {
                SideDrawer { title: "…", on_close, wide: true, {body} }
            }
        };
    };

    let current = asset.current_version_number;
    let filename = version_filename(&rows, viewing().or(current));
    let is_text = filename.as_deref().and_then(text_kind).is_some();
    let format = format_label(&asset, filename.as_deref());
    let mut panes = vec![Pane::Preview, Pane::Analyses, Pane::Versions, Pane::Info];
    if pnex_core::media_analysis::steps_for_kind(&asset.kind).is_empty() {
        panes.retain(|p| *p != Pane::Analyses);
    }

    // Remounts with the version shown: the blob and the 360 viewer start anew.
    let preview = rsx! {
        MediaPreview {
            key: "pv-{current.unwrap_or(0)}-{viewing().unwrap_or(0)}-{is_text}",
            asset: asset.clone(),
            version_override: viewing(),
            show_hd_overlay: hd_running() && viewing().is_none(),
            filename: filename.clone(),
            fill: sheet,
        }
    };
    let old_version = viewing().map(|n| {
        rsx! {
            div { class: "flex flex-wrap items-center justify-between gap-2 rounded-md border border-amber-200 bg-amber-50 px-3 py-2 text-sm text-amber-800",
                span { {t!("media-version-viewing", n : n)} }
                button {
                    class: "font-medium underline hover:no-underline",
                    r#type: "button",
                    onclick: move |_| viewing.set(None),
                    {t!("media-version-back-to-current")}
                }
            }
        }
    });
    let body = match pane() {
        Pane::Preview => rsx! {},
        Pane::Analyses => rsx! {
            div { class: "p-4",
                {
                    rsx! {
                        super::analyses::AnalysesPane {
                            key: "an-{current.unwrap_or(0)}",
                            asset_id: asset_id.clone(),
                            can_write,
                            on_finished: on_changed,
                        }
                    }
                }
            }
        },
        Pane::Versions => rsx! {
            VersionsPane {
                asset: asset.clone(),
                rows: rows.clone(),
                error: versions_error.clone(),
                can_write,
                viewing,
                on_open: move |n: Option<i64>| {
                    viewing.set(n);
                    if !sheet {
                        pane.set(Pane::Preview);
                    }
                },
                on_changed: move |_| {
                    reload.with_mut(|r| *r += 1);
                    on_changed.call(());
                },
            }
        },
        Pane::Info => rsx! {
            InfoPane {
                asset: asset.clone(),
                format: format.clone(),
                can_write,
                object_link: sheet,
                on_changed,
                on_delete: move |_| delete_open.set(true),
            }
        },
    };

    let download = {
        let asset = asset.clone();
        let filename = filename.clone();
        move |_| {
            let asset = asset.clone();
            let filename = filename
                .as_deref()
                .and_then(|f| f.rsplit_once('.'))
                .map(|(_, ext)| ext.to_string());
            spawn(async move {
                downloading.set(true);
                let shown = viewing.peek().to_owned();
                let bytes = match shown {
                    Some(n) => api::media::version_content_bytes(&asset.id, n).await,
                    None => api::media::content_bytes(&asset.id).await,
                };
                save_bytes(
                    &download_filename(&asset, filename.as_deref()),
                    asset.content_type.as_deref().unwrap_or(OPAQUE),
                    bytes,
                );
                downloading.set(false);
            });
        }
    };
    let download_button = rsx! {
        button {
            class: if sheet { BTN_PRIMARY_SM } else { BTN_SECONDARY_SM },
            r#type: "button",
            disabled: downloading(),
            onclick: download,
            if downloading() {
                Gerbe { size: 14, inherit: true }
            } else {
                icons::Download { class: "h-4 w-4" }
            }
            {t!("media-download")}
        }
    };
    let id_for_delete = asset_id.clone();
    let confirm = delete_open().then(|| {
        rsx! {
            ConfirmDialog {
                title: t!("media-delete-confirm-title"),
                message: t!("media-delete-confirm-message"),
                confirm_label: t!("media-delete"),
                on_confirm: move |_| {
                    let id = id_for_delete.clone();
                    spawn(async move {
                        match api::media::delete(&id).await {
                            Ok(_) => {
                                toasts::success(t!("media-deleted"));
                                on_changed.call(());
                                on_close.call(());
                            }
                            Err(err) => toasts::error(err),
                        }
                    });
                    delete_open.set(false);
                },
                on_cancel: move |_| delete_open.set(false),
            }
        }
    });
    let kind = kind_label(&asset);

    if sheet {
        let (id_for_rename, revision) = (asset_id.clone(), asset.revision.clone());
        return rsx! {
            EditorShell {
                on_back: on_close,
                title: asset.name.clone(),
                on_rename: can_write
                    .then(|| Callback::new(move |name: String| {
                        let (id, revision) = (id_for_rename.clone(), revision.clone());
                        spawn(async move {
                            match api::media::rename(&id, &revision, &name).await {
                                Ok(_) => reload.with_mut(|r| *r += 1),
                                Err(err) => toasts::error(err),
                            }
                        });
                    })),
                subtitle: format,
                status: EditorStatus::new(StatusTone::Slate, kind),
                version: viewing().or(current),
                actions: rsx! {
                    for p in panes.into_iter().filter(|p| *p != Pane::Preview) {
                        button {
                            class: BTN_SECONDARY_SM,
                            r#type: "button",
                            aria_pressed: pane() == p,
                            onclick: move |_| pane.set(if pane() == p { Pane::Preview } else { p }),
                            {p.label()}
                        }
                    }
                    {download_button}
                },
                banner: old_version,
                canvas: preview,
            }
            if pane() != Pane::Preview {
                SideDrawer {
                    key: "{pane().label()}",
                    title: pane().label(),
                    on_close: move |_| pane.set(Pane::Preview),
                    {body}
                }
            }
            {confirm}
        };
    }

    let subtitle = match origin_label(&asset) {
        Some(origin) => format!("{kind}, {origin}"),
        None => kind,
    };
    rsx! {
        SideDrawer {
            title: asset.name.clone(),
            subtitle,
            on_close,
            wide: true,
            footer: rsx! {
                Link {
                    class: BTN_PRIMARY_SM,
                    to: Route::MediaSheet {
                        id: asset_id.clone(),
                    },
                    {t!("media-open-sheet")}
                }
                {download_button}
                crate::components::ontology::object_link::ObjectPageLink {
                    kind: pnex_core::resources::KIND_MEDIA_ASSET.to_string(),
                    native_id: asset_id.clone(),
                }
            },
            div { class: "{TAB_BAR} shrink-0 px-4 pt-1", role: "tablist",
                for p in panes {
                    button {
                        class: if pane() == p { TAB_ACTIVE } else { TAB },
                        r#type: "button",
                        role: "tab",
                        aria_selected: pane() == p,
                        onclick: move |_| pane.set(p),
                        {p.label()}
                        if p == Pane::Versions && asset.versions_count > 1 {
                            span { class: "font-mono text-xs font-normal text-slate",
                                "{asset.versions_count}"
                            }
                        }
                    }
                }
            }
            if pane() == Pane::Preview {
                div { class: "flex min-h-0 flex-1 flex-col gap-3 p-4",
                    {old_version}
                    {preview}
                }
            } else {
                {body}
            }
        }
        {confirm}
    }
}

/// Facts, labels, place and deletion of a media.
#[component]
fn InfoPane(
    asset: MediaAsset,
    format: String,
    can_write: bool,
    /// The drawer already has the object link in its footer.
    object_link: bool,
    on_changed: Callback<()>,
    on_delete: Callback<()>,
) -> Element {
    let source_url = asset.source_url().map(str::to_string);
    let facts = [
        (t!("media-col-type"), kind_label(&asset)),
        (t!("media-format"), format),
        (t!("media-col-size"), format_size(asset.size_bytes)),
        (t!("media-info-added"), date_label(&asset.created_at)),
        (t!("media-col-updated"), date_label(&asset.updated_at)),
    ];
    rsx! {
        div { class: "space-y-6 p-4",
            dl { class: "grid grid-cols-[auto_minmax(0,1fr)] gap-x-6 gap-y-2 text-sm",
                for (name, value) in facts {
                    dt { class: "text-slate", {name} }
                    dd { class: "text-ink wrap-anywhere", {value} }
                }
                if let Some(origin) = origin_label(&asset) {
                    dt { class: "text-slate", {t!("media-info-origin")} }
                    dd { class: "text-ink wrap-anywhere",
                        if let Some(url) = source_url {
                            a {
                                class: "text-signal hover:underline",
                                href: "{url}",
                                target: "_blank",
                                rel: "noopener noreferrer",
                                {origin}
                            }
                        } else {
                            {origin}
                        }
                    }
                }
            }
            LabelsEditor {
                kind: pnex_core::resources::KIND_MEDIA_ASSET.to_string(),
                id: asset.id.clone(),
                can_write,
                on_changed,
            }
            crate::components::location_breadcrumb::LocationBreadcrumb {
                kind: pnex_core::resources::KIND_MEDIA_ASSET.to_string(),
                id: asset.id.clone(),
            }
            if object_link {
                div { class: "flex flex-wrap gap-2",
                    crate::components::ontology::object_link::ObjectPageLink {
                        kind: pnex_core::resources::KIND_MEDIA_ASSET.to_string(),
                        native_id: asset.id.clone(),
                    }
                }
            }
            if can_write {
                div { class: "border-t border-line pt-4",
                    button {
                        class: BTN_DANGER,
                        r#type: "button",
                        onclick: move |_| on_delete.call(()),
                        icons::Trash2 { class: "h-4 w-4" }
                        {t!("media-delete")}
                    }
                }
            }
        }
    }
}

/// Versions of a media, newest first, with the verbs of every version list
/// (D221): Open, Compare, Restore.
#[component]
fn VersionsPane(
    asset: MediaAsset,
    rows: Vec<api::media::MediaVersion>,
    error: Option<String>,
    can_write: bool,
    viewing: Signal<Option<i64>>,
    on_open: Callback<Option<i64>>,
    on_changed: Callback<()>,
) -> Element {
    let mut uploading = use_signal(|| false);
    let mut comparing = use_signal(|| None::<i64>);
    let mut delete_target = use_signal(|| None::<i64>);
    let comparable = matches!(asset.media_kind(), MediaKind::Document | MediaKind::Table);
    let active = asset.current_version_number;
    let shown = viewing().or(active);
    let mut rows = rows;
    rows.sort_by_key(|v| std::cmp::Reverse(v.version_number));
    let id_for_add = asset.id.clone();
    let id_for_delete = asset.id.clone();
    rsx! {
        if can_write {
            div { class: "border-b border-line px-4 py-3",
                label { class: "{BTN_SECONDARY_SM} cursor-pointer focus-within:outline-2 focus-within:outline-signal",
                    if uploading() {
                        Gerbe { size: 14 }
                    } else {
                        icons::Upload { class: "h-4 w-4" }
                    }
                    input {
                        class: "sr-only",
                        r#type: "file",
                        aria_label: t!("media-version-upload"),
                        disabled: uploading(),
                        onchange: move |evt| {
                            let files = evt.files();
                            let Some(file) = files.first().cloned() else {
                                return;
                            };
                            let asset_id = id_for_add.clone();
                            let read_error = t!("media-file-read-error");
                            spawn(async move {
                                uploading.set(true);
                                match file.read_bytes().await {
                                    Ok(bytes) => {
                                        let params = UploadParams {
                                            filename: Some(file.name()),
                                            content_type: file.content_type().filter(|c| !c.is_empty()),
                                            ..Default::default()
                                        };
                                        match api::media::add_version(&asset_id, &params, bytes.to_vec())
                                            .await
                                        {
                                            Ok(_) => {
                                                toasts::success(t!("media-upload-added"));
                                                viewing.set(None);
                                                on_changed.call(());
                                            }
                                            Err(err) => toasts::error(err),
                                        }
                                    }
                                    Err(err) => toasts::error(format!("{read_error}: {err:?}")),
                                }
                                uploading.set(false);
                            });
                        },
                    }
                    {t!("media-versions-add")}
                }
            }
        }
        if let Some(e) = error {
            p { class: "{FIELD_ERROR} p-4", role: "alert", "{e}" }
        }
        ul { class: "divide-y divide-line",
            for v in rows {
                VersionLine {
                    key: "{v.id}",
                    asset_id: asset.id.clone(),
                    is_shown: shown == Some(v.version_number),
                    comparable,
                    can_write,
                    on_open: {
                        let n = v.version_number;
                        let current = v.current;
                        move |_| on_open.call((!current).then_some(n))
                    },
                    on_compare: move |n| comparing.set(Some(n)),
                    on_restored: move |_| {
                        viewing.set(None);
                        on_changed.call(());
                    },
                    on_delete: move |n| delete_target.set(Some(n)),
                    version: v,
                }
            }
        }
        if let (Some(from), Some(to)) = (comparing(), active) {
            super::version_diff::VersionDiffDialog {
                asset_id: asset.id.clone(),
                versions: (1..=asset.latest_version_number).collect::<Vec<_>>(),
                from,
                to,
                on_close: move |_| comparing.set(None),
            }
        }
        if let Some(n) = delete_target() {
            ConfirmDialog {
                title: t!("media-version-delete-confirm"),
                message: "",
                confirm_label: t!("media-version-delete"),
                on_confirm: move |_| {
                    let id = id_for_delete.clone();
                    spawn(async move {
                        match api::media::delete_version(&id, n).await {
                            Ok(_) => {
                                toasts::success(t!("media-version-deleted"));
                                if viewing() == Some(n) {
                                    viewing.set(None);
                                }
                                on_changed.call(());
                            }
                            Err(err) if err.status == Some(409) => {
                                toasts::error(t!("media-error-409-last-version"));
                            }
                            Err(err) => toasts::error(err),
                        }
                    });
                    delete_target.set(None);
                },
                on_cancel: move |_| delete_target.set(None),
            }
        }
    }
}

#[component]
fn VersionLine(
    version: api::media::MediaVersion,
    asset_id: String,
    is_shown: bool,
    comparable: bool,
    can_write: bool,
    on_open: EventHandler<()>,
    on_compare: EventHandler<i64>,
    on_restored: EventHandler<()>,
    on_delete: EventHandler<i64>,
) -> Element {
    let mut downloading = use_signal(|| false);
    let n = version.version_number;
    let id_for_restore = asset_id.clone();
    let (filename, mime) = (version.filename.clone(), version.content_type.clone());
    rsx! {
        li { class: if is_shown { "space-y-2 bg-signal-50 px-4 py-3" } else { "space-y-2 px-4 py-3" },
            div { class: "flex items-center gap-2 text-sm",
                span { class: "font-semibold text-ink", "v{n}" }
                if version.current {
                    span { class: "rounded-full border border-green-200 bg-green-50 px-2 text-xs text-green-800",
                        {t!("web-sites-version-active")}
                    }
                }
                span { class: "ml-auto text-xs text-slate",
                    "{crate::components::ontology::short_time(&version.created_at)}"
                }
            }
            p { class: "text-xs text-slate wrap-anywhere",
                "{version.filename}, {format_size(version.size_bytes)}"
            }
            if let Some(note) = &version.note {
                p { class: "line-clamp-2 text-xs text-slate", title: "{note}", "{note}" }
            }
            p { class: "text-xs text-slate",
                crate::components::provenance::ProvenanceLine { p: version.provenance.clone() }
            }
            div { class: "flex flex-wrap items-center gap-2",
                if !is_shown {
                    button {
                        class: BTN_SECONDARY_SM,
                        r#type: "button",
                        onclick: move |_| on_open.call(()),
                        {t!("web-sites-version-open")}
                    }
                }
                if comparable && !version.current {
                    button {
                        class: BTN_SECONDARY_SM,
                        r#type: "button",
                        "data-testid": "media-compare",
                        onclick: move |_| on_compare.call(n),
                        {t!("web-sites-version-compare")}
                    }
                }
                if can_write && !version.current {
                    button {
                        class: BTN_SECONDARY_SM,
                        r#type: "button",
                        onclick: move |_| {
                            let id = id_for_restore.clone();
                            spawn(async move {
                                match api::media::restore(&id, n).await {
                                    Ok(_) => {
                                        toasts::success(t!("media-version-restored"));
                                        on_restored.call(());
                                    }
                                    Err(err) => toasts::error(err),
                                }
                            });
                        },
                        {t!("web-sites-version-restore")}
                    }
                }
                button {
                    class: BTN_SECONDARY_SM,
                    r#type: "button",
                    title: t!("media-download"),
                    aria_label: t!("media-download"),
                    disabled: downloading(),
                    onclick: move |_| {
                        let (id, filename, mime) = (asset_id.clone(), filename.clone(), mime.clone());
                        spawn(async move {
                            downloading.set(true);
                            let bytes = api::media::version_content_bytes(&id, n).await;
                            save_bytes(&filename, &mime, bytes);
                            downloading.set(false);
                        });
                    },
                    if downloading() {
                        Gerbe { size: 14 }
                    } else {
                        icons::Download { class: "h-4 w-4" }
                    }
                }
                if can_write && !version.current {
                    button {
                        class: BTN_DANGER,
                        r#type: "button",
                        title: t!("media-version-delete"),
                        aria_label: t!("media-version-delete"),
                        onclick: move |_| on_delete.call(n),
                        icons::Trash2 { class: "h-4 w-4" }
                    }
                }
            }
        }
    }
}

const OPAQUE: &str = "application/octet-stream";

/// Hands downloaded bytes to the browser (or the app) and says how it went.
fn save_bytes(filename: &str, mime: &str, bytes: Result<Vec<u8>, crate::api::error::ApiError>) {
    match bytes {
        Ok(bytes) if trigger_download(filename, mime, &bytes) => {
            toasts::success(t!("media-download-done"))
        }
        Ok(_) => toasts::error(t!("media-download-failed")),
        Err(err) => toasts::error(format!("{} : {}", t!("media-download-failed"), err.message)),
    }
}
