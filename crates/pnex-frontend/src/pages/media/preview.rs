use super::*;
use crate::components::gerbe::Gerbe;
use crate::components::transport::MediaPlayer;

/// Preview per kind — photo `<img>` via blob URL; panorama/splat via
/// `media_viewer` (host div + mount, retry included); `.ksplat`/`.spz` →
/// badge. Mount: `onmounted` + spawn of the mount, `use_drop` on unmount
/// (tron.rs/login.rs pattern). `version_override` (read-only view of a
/// non-current version) switches the blob to `/versions/{n}/content` —
/// remounted via the parent key. Kind/version pills overlaid top-left
/// (pointer-events-none: the 360 view stays navigable).
#[component]
pub(super) fn MediaPreview(
    asset: MediaAsset,
    version_override: Option<i64>,
    show_hd_overlay: bool,
    filename: Option<String>,
) -> Element {
    let text_kind = filename.as_deref().and_then(text_kind);
    let text_asset_id = asset.id.clone();
    let text = use_resource(move || {
        let id = text_asset_id.clone();
        async move {
            text_kind?;
            let bytes = match version_override {
                Some(n) => api::media::version_content_bytes(&id, n).await,
                None => api::media::content_bytes(&id).await,
            };
            bytes.ok().map(|b| String::from_utf8_lossy(&b).into_owned())
        }
    });
    let mut blob_url = use_signal(|| None::<String>);
    let mut preview_done = use_signal(|| false);
    let mut mount_ok = use_signal(|| true);
    let progress = use_signal(|| None::<crate::util::DownloadProgress>);
    let asset_id = asset.id.clone();
    let host_id = format!("media-preview-{}", asset.id.replace('-', ""));
    let host_id_for_drop = host_id.clone();
    let host_id_for_mount = host_id.clone();
    let is_photo = asset.media_kind() == MediaKind::Photo;
    let is_panorama = asset.media_kind() == MediaKind::Panorama;
    let is_splat = asset.media_kind() == MediaKind::Splat;
    let is_splat_viewable = is_splat && splat_viewable(&asset);
    // The library shows the RAW media (D147): annotations are edited in
    // Data > Annotations and shown by the Visualisation views only.
    let is_floorplan = asset.media_kind() == MediaKind::Floorplan;
    let is_image = is_photo || is_floorplan;
    let is_audio = asset.media_kind() == MediaKind::Audio;
    let is_video = asset.media_kind() == MediaKind::Video;
    let is_mesh = asset.media_kind() == MediaKind::Mesh;

    // Mime cloned BEFORE the effects: a `move` capturing
    // `asset.content_type` = partial move of `asset`, clashing with the
    // asset.* methods of the rsx (E0382 — owned-props school).
    let mime_for_blob = asset.content_type.clone();
    // Blob URL of the displayed version (current or override) (photos; and
    // panos/splats on web — the JS viewer loads the blob URL, not the
    // authenticated API).
    use_effect(move || {
        let path = match version_override {
            Some(n) => api::media::version_content_path(&asset_id, n),
            None => api::media::content_path(&asset_id),
        };
        let mime = mime_for_blob.clone();
        spawn(async move {
            blob_url.set(None);
            mount_ok.set(true);
            preview_done.set(false);
            let url = media_blob_url_tracked(&path, mime.as_deref(), Some(progress)).await;
            blob_url.set(url);
            preview_done.set(true);
        });
    });

    // Viewer mount as soon as the blob URL is ready (retry included in
    // media_viewer::mount) — driven by the effect, not onmounted: the blob
    // URL only arrives after the first render.
    use_effect(move || {
        let url = blob_url();
        let host_id = host_id_for_mount.clone();
        spawn(async move {
            let Some(url) = url else {
                return;
            };
            let kind = if is_panorama {
                "panorama"
            } else if is_splat_viewable {
                "splat"
            } else {
                return;
            };
            let ok = crate::media_viewer::mount(kind, &host_id, &url).await;
            mount_ok.set(ok);
        });
    });

    // Clean viewer unmount (canvas + RAF loop).
    use_drop(move || {
        crate::media_viewer::unmount(&host_id_for_drop);
    });

    // Version pill: "v{n} · current" or "v{n}" (amber) when previewing.
    let version_pill_text: String = match version_override {
        Some(n) => format!("v{n}"),
        None => format!(
            "v{} · {}",
            asset.current_version_number.unwrap_or(0),
            t!("media-version-current")
        ),
    };
    let version_pill_classes: &str = if version_override.is_some() {
        "bg-amber-500/90"
    } else {
        "bg-emerald-500/90"
    };

    rsx! {
        // `relative`: the container anchors the HD overlay (absolute
        // inset-0).
        div {
            class: "relative scene bg-black rounded-lg overflow-hidden flex items-center justify-center min-h-[300px]",
            // Kind + version pills (top-RIGHT overlay, non-interactive —
            // never above the 360 drags; top-left is owned by pannellum's
            // native zoom/fullscreen controls, seen overlapping on screen).
            // Dark backdrop + white text ONLY: mixing the soft info-card
            // classes here produced light-text-on-light-bg (unreadable).
            div { class: "pointer-events-none absolute top-3 right-3 z-10 flex flex-wrap items-center gap-1.5",
                span { class: "inline-flex items-center gap-1 rounded-full bg-black/60 px-2.5 py-1 text-xs font-medium text-white",
                    match asset.media_kind() {
                        MediaKind::Panorama => rsx! {
                            icons::Image { class: "h-3 w-3" }
                        },
                        MediaKind::Splat => rsx! {
                            icons::Cube { class: "h-3 w-3" }
                        },
                        MediaKind::Floorplan => rsx! {
                            icons::Map { class: "h-3 w-3" }
                        },
                        MediaKind::Photo => rsx! {
                            icons::Image { class: "h-3 w-3" }
                        },
                        MediaKind::Model => rsx! {
                            icons::Eye { class: "h-3 w-3" }
                        },
                        MediaKind::Document => rsx! {
                            icons::BookOpen { class: "h-3 w-3" }
                        },
                        MediaKind::Table => rsx! {
                            icons::Database { class: "h-3 w-3" }
                        },
                        MediaKind::Audio => rsx! {
                            icons::Activity { class: "h-3 w-3" }
                        },
                        MediaKind::Video => rsx! {
                            icons::Video { class: "h-3 w-3" }
                        },
                        MediaKind::Mesh => rsx! {
                            icons::Cube { class: "h-3 w-3" }
                        },
                    }
                    {kind_label(&asset)}
                }
                span { class: "rounded-full px-2.5 py-1 text-xs font-medium text-white {version_pill_classes}",
                    "{version_pill_text}"
                }
            }
            if let Some(kind) = text_kind {
                match text.cloned().flatten() {
                    Some(body) => rsx! {
                        TextPreview { body, kind, title: asset.name.clone() }
                    },
                    None if text.finished() => rsx! {
                        span { class: "text-sm text-gray-300", {t!("media-preview-unavailable")} }
                    },
                    None => rsx! {
                        Gerbe { size: 36, inherit: true }
                    },
                }
            } else if is_image {
                match blob_url() {
                    Some(url) => rsx! {
                        // `relative w-full` container: the img fills the
                        // preview WIDTH (small images are upscaled too — a
                        // tiny demo PNG must not stay thumbnail-sized).
                        // `h-auto` keeps the element box at the drawn
                        // content box (no letterbox); `max-h` only clamps
                        // unusually tall images.
                        div { class: "relative w-full",
                            img {
                                src: "{url}",
                                class: "mx-auto h-auto w-full max-h-[560px] object-contain",
                                alt: "{asset.name}",
                            }
                        }
                    },
                    None if preview_done() => rsx! {
                        div { class: "p-6 text-center",
                            icons::Image { class: "h-10 w-10 text-gray-500 mx-auto mb-2" }
                            span { class: "text-sm text-gray-300", {t!("media-preview-unavailable")} }
                        }
                    },
                    None => rsx! {
                        Gerbe { size: 36, inherit: true }
                    },
                }
            } else if is_audio {
                match blob_url() {
                    Some(url) => rsx! {
                        div { class: "w-full p-6",
                            MediaPlayer { id: "media-preview-player", src: url, video: false }
                        }
                    },
                    None => rsx! {
                        Gerbe { size: 36, inherit: true }
                    },
                }
            } else if is_video {
                match blob_url() {
                    Some(url) => rsx! {
                        div { class: "w-full p-3",
                            MediaPlayer { id: "media-preview-player", src: url, video: true }
                        }
                    },
                    None => rsx! {
                        Gerbe { size: 36, inherit: true }
                    },
                }
            } else if is_mesh {
                match blob_url() {
                    Some(url) => rsx! {
                        div { class: "w-full",
                            crate::components::mesh_viewer::MeshViewer { host_id: host_id.clone(), url }
                        }
                    },
                    None => rsx! {
                        Gerbe { size: 36, inherit: true }
                    },
                }
            } else if is_panorama || is_splat_viewable {
                // Height in INLINE style: pannellum sets `.pnlm-container`
                // (height: 100%, loaded after Tailwind) on the host itself
                // → height:100% of an unsized parent = 0 px (invisible
                // canvas, black box — seen 2026-09-10). Inline keeps
                // precedence whatever the stylesheet order.
                div {
                    id: "{host_id}",
                    class: "w-full h-[420px]",
                    style: "height: 420px",
                }
                crate::components::download_progress::MediaDownloadProgress { progress: progress() }
                if is_panorama && show_hd_overlay {
                    // Take 360 V2: the displayed preview is the phone's
                    // fast render (v1) — the real 360° HD (v2) is being
                    // stitched server-side. COMPACT bottom banner with
                    // `pointer-events-none`: the 360 view stays fully
                    // navigable underneath (seen on device 2026-09-10: a
                    // fullscreen overlay blocked drag/zoom). The page
                    // switches to HD by itself when the job succeeds.
                    div { class: "absolute inset-x-0 bottom-0 z-10 pointer-events-none flex flex-col items-center gap-1 p-3",
                        div { class: "flex items-center gap-2 bg-black/70 rounded-full px-4 py-2",
                            Gerbe { size: 16, inherit: true }
                            span { class: "text-xs font-semibold text-white",
                                {t!("media-stitch-hd-title")}
                            }
                        }
                        div { class: "text-xs text-gray-300 bg-black/50 rounded-lg px-3 py-1 max-w-[92%] text-center",
                            {t!("media-stitch-hd-text")}
                        }
                    }
                }
                if !mount_ok() {
                    // Native fallback: the equirect as a flat image
                    // (immediate validation of the capture on the phone);
                    // the interactive 360 view remains on the web UI.
                    if is_panorama {
                        match blob_url() {
                            Some(url) => rsx! {
                                div { class: "absolute inset-0 flex flex-col items-center justify-center p-2",
                                    img {
                                        src: "{url}",
                                        class: "max-h-[360px] w-auto object-contain",
                                        alt: "{asset.name}",
                                    }
                                    span { class: "text-xs text-gray-400 mt-1", {t!("media-preview-pano-flat")} }
                                }
                            },
                            None => rsx! {
                                div { class: "absolute inset-0 flex items-center justify-center",
                                    span { class: "text-sm text-gray-300", {t!("media-preview-unavailable")} }
                                }
                            },
                        }
                    } else {
                        div { class: "absolute inset-0 flex items-center justify-center",
                            span { class: "text-sm text-gray-300", {t!("media-preview-unavailable")} }
                        }
                    }
                }
            } else {
                div { class: "p-6 text-center",
                    icons::Cube { class: "h-10 w-10 text-gray-500 mx-auto mb-2" }
                    span { class: "text-sm text-gray-300", {t!("media-preview-unavailable")} }
                }
            }
        }
    }
}

/// Markdown rendered by the sanitizing converter (raw HTML and images
/// dropped). HTML in a sandboxed iframe: opaque origin, no script, no
/// remote load, so never on the app origin (R11).
#[component]
fn TextPreview(body: String, kind: TextKind, title: String) -> Element {
    if kind == TextKind::Html {
        let doc = format!(
            "<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'; img-src data:\">{body}"
        );
        return rsx! {
            iframe {
                class: "h-[560px] w-full bg-white",
                "sandbox": "",
                srcdoc: "{doc}",
                title: "{title}",
            }
        };
    }
    let html = crate::components::markdown::to_html(&body);
    rsx! {
        div {
            class: "ai-md max-h-[560px] w-full overflow-auto bg-white p-6 text-left text-sm text-gray-900",
            dangerous_inner_html: "{html}",
        }
    }
}

/// Splats with a V1 preview: .splat/.ply (gsplat.js); .ksplat/.spz without
/// preview (badge — Spark.js documented as plan B).
fn splat_viewable(asset: &MediaAsset) -> bool {
    asset
        .metadata
        .as_ref()
        .and_then(|m| m.get("format"))
        .and_then(|f| f.as_str())
        .is_none_or(|format| format == "splat" || format == "ply")
}
