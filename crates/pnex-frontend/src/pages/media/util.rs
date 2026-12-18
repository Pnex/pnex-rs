use super::*;

/// Icon of a media kind.
pub(super) fn kind_icon(kind: MediaKind, class: &'static str) -> Element {
    let class = class.to_string();
    match kind {
        MediaKind::Photo | MediaKind::Panorama => rsx! {
            icons::Image { class }
        },
        MediaKind::Splat | MediaKind::Mesh => rsx! {
            icons::Cube { class }
        },
        MediaKind::Floorplan => rsx! {
            icons::Map { class }
        },
        MediaKind::Model => rsx! {
            icons::Eye { class }
        },
        MediaKind::Document => rsx! {
            icons::BookOpen { class }
        },
        MediaKind::Table => rsx! {
            icons::Database { class }
        },
        MediaKind::Audio => rsx! {
            icons::Activity { class }
        },
        MediaKind::Video => rsx! {
            icons::Video { class }
        },
    }
}

/// Where a media comes from, in words: the site it was read on, the person
/// who uploaded it, or what wrote it.
pub(super) fn origin_label(asset: &MediaAsset) -> Option<String> {
    if let Some(host) = asset.source_url().and_then(url_host) {
        return Some(t!("media-origin-collected", host: host).to_string());
    }
    let source = asset.source_ref.as_deref()?;
    let label = crate::components::provenance::source_label(source);
    Some(if source.starts_with("manual:") {
        t!("media-origin-uploaded", name: label).to_string()
    } else {
        label
    })
}

/// `www.example.com` of `https://www.example.com/a?b`, without `www.`.
fn url_host(url: &str) -> Option<&str> {
    let host = url.split_once("://")?.1.split(['/', '?', '#']).next()?;
    let host = host.rsplit_once('@').map_or(host, |(_, h)| h);
    Some(host.strip_prefix("www.").unwrap_or(host)).filter(|h| !h.is_empty())
}

/// Short format label: splat `metadata.format`
/// first (content_type is octet-stream there), else a compact content
/// type; panoramas get a "· 360°" suffix (GPano metadata carries no
/// pixel dimensions — the strip stays honest with the API contract).
/// The server keeps some texts as opaque bytes (R12): the file name tells then.
pub(super) fn format_label(asset: &MediaAsset, filename: Option<&str>) -> String {
    if let Some(format) = asset
        .metadata
        .as_ref()
        .and_then(|m| m.get("format"))
        .and_then(|f| f.as_str())
    {
        return format.to_uppercase();
    }
    let short = match asset.content_type.as_deref().unwrap_or("") {
        "image/jpeg" => "JPEG",
        "image/png" => "PNG",
        "image/webp" => "WEBP",
        "image/heic" | "image/heif" => "HEIC",
        "model/gltf-binary" => "GLB",
        other => {
            return match filename.and_then(|f| f.rsplit_once('.')) {
                Some((_, ext)) => ext.to_uppercase(),
                None if other.is_empty() => "—".to_string(),
                None => other.to_string(),
            }
        }
    };
    if asset.media_kind() == MediaKind::Panorama {
        format!("{short} · 360°")
    } else {
        short.to_string()
    }
}

pub(super) fn kind_label(asset: &MediaAsset) -> String {
    match asset.media_kind() {
        MediaKind::Photo => t!("media-kind-photo").to_string(),
        MediaKind::Panorama => t!("media-kind-panorama").to_string(),
        MediaKind::Splat => t!("media-kind-splat").to_string(),
        MediaKind::Floorplan => t!("media-kind-floorplan").to_string(),
        MediaKind::Model => t!("media-kind-model").to_string(),
        MediaKind::Document => t!("media-kind-document").to_string(),
        MediaKind::Table => t!("media-kind-table").to_string(),
        MediaKind::Audio => t!("media-kind-audio").to_string(),
        MediaKind::Video => t!("media-kind-video").to_string(),
        MediaKind::Mesh => t!("media-kind-mesh").to_string(),
    }
}

/// Download filename: sanitized asset name (safe chars, spaces → `_`) plus
/// extension inferred when missing — the version has no readable field from
/// the detail, derive from name + content_type (the name entered at upload
/// often carries the extension already).
pub(super) fn download_filename(asset: &MediaAsset, ext: Option<&str>) -> String {
    let base = asset
        .name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ' ') {
                c
            } else {
                '_'
            }
        })
        .collect::<String>()
        .trim()
        .replace(' ', "_");
    let base = if base.is_empty() {
        format!("media-{}", asset.id)
    } else {
        base
    };
    match extension_for(asset).or(ext) {
        Some(ext) if !base.to_lowercase().ends_with(&format!(".{ext}")) => {
            format!("{base}.{ext}")
        }
        _ => base,
    }
}

/// Inferred extension: `metadata.format` first (splats — content_type is
/// then `application/octet-stream`), else content_type.
pub(super) fn extension_for(asset: &MediaAsset) -> Option<&'static str> {
    if let Some(format) = asset
        .metadata
        .as_ref()
        .and_then(|m| m.get("format"))
        .and_then(|f| f.as_str())
    {
        match format {
            "splat" => return Some("splat"),
            "ply" => return Some("ply"),
            "ksplat" => return Some("ksplat"),
            "spz" => return Some("spz"),
            _ => {}
        }
    }
    let ext = match asset.content_type.as_deref().unwrap_or("") {
        "image/jpeg" => "jpg",
        "image/png" => "png",
        "image/webp" => "webp",
        "image/heic" | "image/heif" => "heic",
        "model/gltf-binary" => "glb",
        // Documents and tables (doc-search.md).
        "application/pdf" => "pdf",
        "text/plain" => "txt",
        "text/markdown" => "md",
        "text/csv" => "csv",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document" => "docx",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" => "xlsx",
        "application/vnd.oasis.opendocument.spreadsheet" => "ods",
        _ => "",
    };
    if ext.is_empty() {
        None
    } else {
        Some(ext)
    }
}

/// Splits a search snippet into `(text, highlighted)` parts: the server wraps
/// matches in ⟦ and ⟧ (markers dropped). Rendered as text nodes only — the
/// snippet is user data, never HTML.
pub(super) fn snippet_parts(snippet: &str) -> Vec<(String, bool)> {
    let mut parts: Vec<(String, bool)> = Vec::new();
    let mut current = String::new();
    let mut inside = false;
    for c in snippet.chars() {
        if c == '⟦' || c == '⟧' {
            if !current.is_empty() {
                let text = std::mem::take(&mut current);
                // Postgres splits `E-0457` into `⟦E⟧⟦-0457⟧`: adjacent
                // highlights merge into one.
                match parts.last_mut() {
                    Some((prev, true)) if inside => prev.push_str(&text),
                    _ => parts.push((text, inside)),
                }
            }
            inside = c == '⟦';
        } else {
            current.push(c);
        }
    }
    if !current.is_empty() {
        parts.push((current, inside));
    }
    parts
}

/// Text preview of a stored file, from its file name: the server keeps
/// Markdown and HTML as opaque bytes (R12), so the type cannot tell.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum TextKind {
    Markdown,
    Html,
}

pub(super) fn text_kind(filename: &str) -> Option<TextKind> {
    let ext = filename.rsplit_once('.')?.1.to_ascii_lowercase();
    match ext.as_str() {
        "md" | "markdown" => Some(TextKind::Markdown),
        "html" | "htm" => Some(TextKind::Html),
        _ => None,
    }
}

/// File name of version `n` among the loaded versions.
pub(super) fn version_filename(
    rows: &[crate::api::media::MediaVersion],
    n: Option<i64>,
) -> Option<String> {
    rows.iter()
        .find(|v| Some(v.version_number) == n)
        .map(|v| v.filename.clone())
}

#[cfg(test)]
mod tests {
    use super::{snippet_parts, text_kind, url_host, TextKind};

    #[test]
    fn text_kind_from_extension() {
        assert!(text_kind("page.MD") == Some(TextKind::Markdown));
        assert!(text_kind("a.b.html") == Some(TextKind::Html));
        assert!(text_kind("x.pdf").is_none());
        assert!(text_kind("md").is_none());
    }

    #[test]
    fn url_host_drops_www_port_kept_and_credentials() {
        assert_eq!(url_host("https://www.example.com/a?b"), Some("example.com"));
        assert_eq!(
            url_host("http://u:p@example.com:81"),
            Some("example.com:81")
        );
        assert_eq!(url_host("https:///x"), None);
        assert_eq!(url_host("nope"), None);
    }

    #[test]
    fn snippet_parts_splits_on_markers() {
        let parts = snippet_parts("a ⟦b⟧ c ⟦<i>⟧");
        assert_eq!(
            parts,
            vec![
                ("a ".to_string(), false),
                ("b".to_string(), true),
                (" c ".to_string(), false),
                ("<i>".to_string(), true),
            ]
        );
        assert!(snippet_parts("").is_empty());
        assert_eq!(
            snippet_parts("code ⟦E⟧⟦-0457⟧ ok"),
            vec![
                ("code ".to_string(), false),
                ("E-0457".to_string(), true),
                (" ok".to_string(), false),
            ]
        );
    }
}
