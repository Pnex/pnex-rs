//! API client of Pages (pages.md #21): list, create, rename, delete, named
//! versions, and the websocket URL of the live editor.

use pnex_core::ontology::api::ObjectRef;
use pnex_core::pages::{
    CreateDoc, CreateDocComment, CreateDocVersion, DocComment, DocReference, DocSummary,
    DocVersionState, DocVersionSummary, LinkMentions, LinkedMentions, PatchDoc, PatchDocComment,
};
use uuid::Uuid;

use crate::api::client;
use crate::api::error::ApiError;

pub async fn list() -> Result<Vec<DocSummary>, ApiError> {
    list_filtered(None, None).await
}

/// Same as [`list`], narrowed by a title search and a label (D218).
pub async fn list_filtered(
    search: Option<&str>,
    label: Option<&str>,
) -> Result<Vec<DocSummary>, ApiError> {
    let query = client::filter_query(&[("search", search), ("label", label)]);
    client::request_all(&format!("/api/v1/docs{query}")).await
}

/// One page of the most recently edited docs (server order: `updated_at` desc).
pub async fn recent(limit: u32) -> Result<pnex_core::pagination::Paginated<DocSummary>, ApiError> {
    client::request(
        reqwest::Method::GET,
        &format!("/api/v1/docs?limit={limit}"),
        None,
    )
    .await
}

pub async fn create(title: String, template: Option<String>) -> Result<DocSummary, ApiError> {
    client::request(
        reqwest::Method::POST,
        "/api/v1/docs",
        Some(
            serde_json::to_value(CreateDoc {
                title,
                template,
                markdown: None,
                lang: Some(crate::i18n::current_tag()),
            })
            .unwrap_or_default(),
        ),
    )
    .await
}

pub async fn detail(id: Uuid) -> Result<DocSummary, ApiError> {
    client::request(reqwest::Method::GET, &format!("/api/v1/docs/{id}"), None).await
}

pub async fn rename(id: Uuid, revision: &str, title: String) -> Result<DocSummary, ApiError> {
    client::request(
        reqwest::Method::PATCH,
        &client::expecting(&format!("/api/v1/docs/{id}"), revision),
        Some(serde_json::to_value(PatchDoc { title }).unwrap_or_default()),
    )
    .await
}

pub async fn delete(id: Uuid) -> Result<(), ApiError> {
    client::request_opt::<serde_json::Value>(
        reqwest::Method::DELETE,
        &format!("/api/v1/docs/{id}"),
        None,
    )
    .await
    .map(|_| ())
}

/// Objects the page mentions, with their current title.
pub async fn mentions(id: Uuid) -> Result<Vec<ObjectRef>, ApiError> {
    client::request_all(&format!("/api/v1/docs/{id}/mentions")).await
}

/// Pages that mention this one.
pub async fn backlinks(id: Uuid) -> Result<Vec<DocReference>, ApiError> {
    client::request_all(&format!("/api/v1/docs/{id}/backlinks")).await
}

/// Pages whose text names this one without a link.
pub async fn unlinked_mentions(id: Uuid) -> Result<Vec<DocReference>, ApiError> {
    client::request_all(&format!("/api/v1/docs/{id}/unlinked-mentions")).await
}

/// Links to `id` the places of the page `source` that name it.
pub async fn link_mentions(id: Uuid, source: Uuid) -> Result<LinkedMentions, ApiError> {
    client::request(
        reqwest::Method::POST,
        &format!("/api/v1/docs/{id}/unlinked-mentions"),
        Some(serde_json::to_value(LinkMentions { page_id: source }).unwrap_or_default()),
    )
    .await
}

/// Every named version of the page, newest first (all pages).
pub async fn versions(id: Uuid) -> Result<Vec<DocVersionSummary>, ApiError> {
    client::request_all(&format!("/api/v1/docs/{id}/versions")).await
}

pub async fn create_version(id: Uuid, label: String) -> Result<DocVersionSummary, ApiError> {
    client::request(
        reqwest::Method::POST,
        &format!("/api/v1/docs/{id}/versions"),
        Some(serde_json::to_value(CreateDocVersion { label }).unwrap_or_default()),
    )
    .await
}

/// `POST /api/v1/docs/{id}/versions/{n}/approve` — a person approves a
/// frozen version (D210).
pub async fn approve_version(id: Uuid, n: i64) -> Result<DocVersionSummary, ApiError> {
    client::request(
        reqwest::Method::POST,
        &format!("/api/v1/docs/{id}/versions/{n}/approve"),
        None,
    )
    .await
}

/// `GET /api/v1/docs/{id}/versions/{n}/pdf` — the version as a PDF, in
/// the UI language (D209).
pub async fn version_pdf(id: Uuid, n: i64) -> Result<Vec<u8>, ApiError> {
    let lang = crate::i18n::current_tag();
    client::request_bytes(
        reqwest::Method::GET,
        &format!("/api/v1/docs/{id}/versions/{n}/pdf?lang={lang}"),
    )
    .await
}

pub async fn version_state(id: Uuid, n: i64) -> Result<DocVersionState, ApiError> {
    client::request(
        reqwest::Method::GET,
        &format!("/api/v1/docs/{id}/versions/{n}"),
        None,
    )
    .await
}

/// Every comment of the page, oldest first (all pages).
pub async fn comments(id: Uuid) -> Result<Vec<DocComment>, ApiError> {
    client::request_all(&format!("/api/v1/docs/{id}/comments")).await
}

pub async fn create_comment(id: Uuid, input: CreateDocComment) -> Result<(), ApiError> {
    client::request_opt::<serde_json::Value>(
        reqwest::Method::POST,
        &format!("/api/v1/docs/{id}/comments"),
        Some(serde_json::to_value(input).unwrap_or_default()),
    )
    .await
    .map(|_| ())
}

pub async fn update_comment(
    id: Uuid,
    cid: i64,
    revision: &str,
    input: PatchDocComment,
) -> Result<(), ApiError> {
    client::request_opt::<serde_json::Value>(
        reqwest::Method::PATCH,
        &client::expecting(&format!("/api/v1/docs/{id}/comments/{cid}"), revision),
        Some(serde_json::to_value(input).unwrap_or_default()),
    )
    .await
    .map(|_| ())
}

pub async fn delete_comment(id: Uuid, cid: i64) -> Result<(), ApiError> {
    client::request_opt::<serde_json::Value>(
        reqwest::Method::DELETE,
        &format!("/api/v1/docs/{id}/comments/{cid}"),
        None,
    )
    .await
    .map(|_| ())
}

/// `/ws/doc/{id}` URL with a fresh one-time ticket; `None` without a
/// session or when the server is unreachable.
pub async fn live_ws_url(id: Uuid) -> Option<String> {
    let ticket = crate::api::cameras::ws_ticket().await.ok()?;
    let base = crate::api::config::api_base();
    Some(format!(
        "{}/ws/doc/{id}?ticket={}",
        crate::api::cameras::ws_base(&base),
        crate::api::media::urlencode(&ticket)
    ))
}
