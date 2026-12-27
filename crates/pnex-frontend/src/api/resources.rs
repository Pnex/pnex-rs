//! Client API of the cross-cutting organisation layer (D42): labels,
//! containment, edges, folders, cross-kind search. Mirror types of the
//! `/api/v1/resources` controller.

#![allow(dead_code)]

use std::collections::BTreeMap;

use serde::Deserialize;

use crate::api::client;
use crate::api::error::ApiError;

/// Labels of a resource (own).
pub type LabelSet = BTreeMap<String, Option<String>>;

/// D42 edge (cross links with placement).
#[derive(Debug, Clone, Deserialize)]
pub struct Edge {
    pub id: i64,
    pub relation: String,
    pub source_kind: String,
    pub source_id: String,
    pub target_kind: String,
    pub target_id: String,
    pub placement: Option<serde_json::Value>,
    pub created_at: String,
}

/// Dossier (kind `folder`).
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Folder {
    pub id: i64,
    pub name: String,
    pub emoji: Option<String>,
    created_at: String,
    updated_at: String,
}

/// Cross-kind search (effective labels).
#[derive(Debug, Clone, Deserialize)]
pub struct SearchHit {
    pub kind: String,
    pub id: String,
}

// ─────────────────────────── labels ───────────────────────────

/// Max ids accepted by one `labels/query` call (server bound).
pub const LABELS_BATCH_MAX: usize = 200;

/// `POST /api/v1/resources/labels/query`: own labels of a page of rows
/// (`kind` + stringified PKs, at most [`LABELS_BATCH_MAX`]). Ids without
/// labels are absent from the returned map.
pub async fn labels_batch(
    kind: &str,
    ids: Vec<String>,
) -> Result<std::collections::HashMap<String, LabelSet>, ApiError> {
    #[derive(Deserialize)]
    struct Dto {
        #[serde(default)]
        labels: std::collections::HashMap<String, LabelSet>,
    }
    let dto: Dto = client::request(
        reqwest::Method::POST,
        "/api/v1/resources/labels/query",
        Some(serde_json::json!({ "kind": kind, "ids": ids })),
    )
    .await?;
    Ok(dto.labels)
}

/// A label name already used in the org, with its known values.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct LabelCatalogEntry {
    pub name: String,
    #[serde(default)]
    pub values: Vec<String>,
    pub count: i64,
}

/// `GET /api/v1/resources/labels/catalog`: picker suggestions (all pages).
pub async fn labels_catalog() -> Result<Vec<LabelCatalogEntry>, ApiError> {
    client::request_all("/api/v1/resources/labels/catalog").await
}

/// The id is encoded: a pack pipeline's ref holds a `/`.
fn labels_path(kind: &str, id: &str) -> String {
    format!(
        "/api/v1/resources/{kind}/{}/labels",
        crate::api::media::urlencode(id)
    )
}

/// Labels of a resource and the revision its next write sends back.
#[derive(Debug, Clone, Deserialize)]
pub struct Labels {
    pub labels: LabelSet,
    pub revision: String,
}

/// `GET /api/v1/resources/{kind}/{id}/labels`.
pub async fn get_labels(kind: &str, id: &str) -> Result<Labels, ApiError> {
    client::request(reqwest::Method::GET, &labels_path(kind, id), None).await
}

/// `PUT /api/v1/resources/{kind}/{id}/labels` — replaces the whole doc.
pub async fn put_labels(
    kind: &str,
    id: &str,
    revision: &str,
    labels: &LabelSet,
) -> Result<Labels, ApiError> {
    client::request(
        reqwest::Method::PUT,
        &client::expecting(&labels_path(kind, id), revision),
        Some(serde_json::json!({ "labels": labels })),
    )
    .await
}

// ─────────────────────────── containment ───────────────────────────

/// Tree node (parent/path/children).
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct RefNode {
    pub kind: String,
    pub id: String,
    /// Display name (folders only).
    pub name: Option<String>,
    pub emoji: Option<String>,
    pub sort_key: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Containment {
    pub revision: String,
    pub parent: Option<RefNode>,
    /// Path leaf → root (parent excluded).
    pub path: Vec<RefNode>,
    pub children: Vec<RefNode>,
}

/// `GET …/containment`.
pub async fn get_containment(kind: &str, id: &str) -> Result<Containment, ApiError> {
    client::request(
        reqwest::Method::GET,
        &format!("/api/v1/resources/{kind}/{id}/containment"),
        None,
    )
    .await
}

/// `PUT …/containment` — (re)parents; `None` = detaches. `from` = the folder the user
/// saw it in, if any: moved elsewhere since, nothing is written.
pub async fn set_parent(
    kind: &str,
    id: &str,
    parent: Option<(&str, &str)>,
    from: Option<&str>,
) -> Result<Containment, ApiError> {
    let now = get_containment(kind, id).await?;
    let moved = |folder: &str| {
        !now.parent
            .as_ref()
            .is_some_and(|p| p.kind == "folder" && p.id == folder)
    };
    if from.is_some_and(moved) {
        return Err(ApiError {
            status: Some(409),
            ..ApiError::local(
                pnex_core::err_codes::ITEM_VERSION_CONFLICT,
                "moved elsewhere since it was read",
                None,
            )
        });
    }
    let body = match parent {
        Some((pk, pi)) => serde_json::json!({"parent": {"kind": pk, "id": pi}}),
        None => serde_json::json!({"parent": null}),
    };
    client::request(
        reqwest::Method::PUT,
        &client::expecting(
            &format!("/api/v1/resources/{kind}/{id}/containment"),
            &now.revision,
        ),
        Some(body),
    )
    .await
}

// ─────────────────────────── edges ───────────────────────────

/// `POST /api/v1/resources/edges` — 201 or 409 (duplicate).
pub async fn create_edge(
    relation: &str,
    source: (&str, &str),
    target: (&str, &str),
    placement: Option<serde_json::Value>,
) -> Result<Edge, ApiError> {
    let (sk, si) = source;
    let (tk, ti) = target;
    client::request(
        reqwest::Method::POST,
        "/api/v1/resources/edges",
        Some(serde_json::json!({
            "relation": relation,
            "source_kind": sk,
            "source_id": si,
            "target_kind": tk,
            "target_id": ti,
            "placement": placement,
        })),
    )
    .await
}

/// `DELETE /api/v1/resources/edges/{id}`.
/// 204 without body → `request_opt` (a `request` would raise "empty response").
pub async fn delete_edge(id: i64) -> Result<(), ApiError> {
    client::request_opt::<serde_json::Value>(
        reqwest::Method::DELETE,
        &format!("/api/v1/resources/edges/{id}"),
        None,
    )
    .await
    .map(|_| ())
}

// ─────────────────────────── folders ───────────────────────────

/// `POST /api/v1/resources/folders`.
pub async fn create_folder(name: &str, emoji: Option<&str>) -> Result<Folder, ApiError> {
    client::request(
        reqwest::Method::POST,
        "/api/v1/resources/folders",
        Some(serde_json::json!({"name": name, "emoji": emoji})),
    )
    .await
}

/// `DELETE /api/v1/resources/folders/{id}` — subtree re-rooted.
/// 204 without body → `request_opt` (a `request` would raise "empty response").
pub async fn delete_folder(id: i64) -> Result<(), ApiError> {
    client::request_opt::<serde_json::Value>(
        reqwest::Method::DELETE,
        &format!("/api/v1/resources/folders/{id}"),
        None,
    )
    .await
    .map(|_| ())
}

// ─────────────────────────── recherche ───────────────────────────

/// `GET /api/v1/resources/search?label=&kinds=`: cross-kind label search
/// (all pages).
pub async fn search(label: &str, kinds: Option<Vec<&str>>) -> Result<Vec<SearchHit>, ApiError> {
    let kinds = kinds.map(|k| k.join(","));
    let query = client::filter_query(&[("label", Some(label)), ("kinds", kinds.as_deref())]);
    client::request_all(&format!("/api/v1/resources/search{query}")).await
}

/// `GET /api/v1/resources/{kind}/{id}/location` — site breadcrumb(s).
pub async fn location(
    kind: &str,
    id: &str,
) -> Result<pnex_core::resources::ResourceLocations, ApiError> {
    client::request(
        reqwest::Method::GET,
        &format!("/api/v1/resources/{kind}/{id}/location"),
        None,
    )
    .await
}

/// Approves version `n` of a versioned object (ontology.md D1066).
pub async fn approve_version(
    kind: &str,
    id: &str,
    n: i64,
) -> Result<pnex_core::provenance::Provenance, ApiError> {
    client::request(
        reqwest::Method::POST,
        &format!("/api/v1/resources/{kind}/{id}/versions/{n}/approve"),
        None,
    )
    .await
}
