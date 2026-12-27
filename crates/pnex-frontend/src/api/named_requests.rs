//! Named requests on connectors (connectors.md D1160–D1239) and the journal of the calls
//! to outside systems.

use pnex_core::external_calls::ExternalCall;
use pnex_core::named_query::{
    ApiService, ApiServiceAdd, NamedQuery, NamedRequestCollection, NamedRequestCollectionInput,
    NamedRequestCopy, NamedRequestResult, NamedRequestTest, NamedRequestUpdate,
    NamedRequestVersion, NamedRequestView,
};
use pnex_core::Paginated;
use reqwest::Method;

use super::client;
use super::error::ApiError;

const BASE: &str = "/api/v1/named-requests";

fn body(v: &impl serde::Serialize) -> Option<serde_json::Value> {
    Some(serde_json::to_value(v).unwrap_or_default())
}

/// `label`: D218 filter, empty = all; the requests of the packs carry none. `collection`:
/// an id, empty = every collection.
pub async fn list(
    collection: &str,
    label: &str,
    search: &str,
) -> Result<Vec<NamedRequestView>, ApiError> {
    let query = client::filter_query(&[
        ("collection", Some(collection)),
        ("label", Some(label)),
        ("search", Some(search)),
    ]);
    client::request_all(&format!("{BASE}{query}")).await
}

pub async fn get(id: &str) -> Result<NamedRequestView, ApiError> {
    client::request(Method::GET, &format!("{BASE}/{id}"), None).await
}

/// One page of the requests that match `search`, for a picker.
pub async fn search(search: &str, limit: i64) -> Result<Paginated<NamedRequestView>, ApiError> {
    let limit = limit.to_string();
    let query = client::filter_query(&[("search", Some(search)), ("limit", Some(&limit))]);
    client::request(Method::GET, &format!("{BASE}{query}"), None).await
}

const COLLECTIONS: &str = "/api/v1/named-request-collections";

pub async fn collections() -> Result<Vec<NamedRequestCollection>, ApiError> {
    client::request_all(COLLECTIONS).await
}

/// `id`: the collection to rename, absent to make one.
pub async fn save_collection(
    read: Option<(&str, &str)>,
    input: &NamedRequestCollectionInput,
) -> Result<NamedRequestCollection, ApiError> {
    match read {
        Some((id, revision)) => {
            client::request(
                Method::PATCH,
                &client::expecting(&format!("{COLLECTIONS}/{id}"), revision),
                body(input),
            )
            .await
        }
        None => client::request(Method::POST, COLLECTIONS, body(input)).await,
    }
}

pub async fn delete_collection(id: &str) -> Result<(), ApiError> {
    client::request_opt::<serde_json::Value>(Method::DELETE, &format!("{COLLECTIONS}/{id}"), None)
        .await
        .map(|_| ())
}

const SERVICES: &str = "/api/v1/api-services";

/// One page of the catalogue of APIs (D1324).
pub async fn services(
    search: &str,
    limit: i64,
    offset: i64,
) -> Result<Paginated<ApiService>, ApiError> {
    let (limit, offset) = (limit.to_string(), offset.to_string());
    let query = client::filter_query(&[
        ("search", Some(search)),
        ("limit", Some(&limit)),
        ("offset", Some(&offset)),
    ]);
    client::request(Method::GET, &format!("{SERVICES}{query}"), None).await
}

pub async fn add_service(
    key: &str,
    input: &ApiServiceAdd,
) -> Result<NamedRequestCollection, ApiError> {
    client::request(Method::POST, &format!("{SERVICES}/{key}"), body(input)).await
}

pub async fn remove_service(key: &str) -> Result<(), ApiError> {
    client::request_opt::<serde_json::Value>(Method::DELETE, &format!("{SERVICES}/{key}"), None)
        .await
        .map(|_| ())
}

/// `known`: the id and the version read, absent for a new request.
pub async fn save(
    known: Option<(&str, i32)>,
    definition: &NamedQuery,
) -> Result<NamedRequestView, ApiError> {
    match known {
        Some((id, expected_version)) => {
            let update = NamedRequestUpdate {
                expected_version,
                definition: definition.clone(),
            };
            client::request(Method::PUT, &format!("{BASE}/{id}"), body(&update)).await
        }
        None => client::request(Method::POST, BASE, body(definition)).await,
    }
}

pub async fn copy(id: &str) -> Result<NamedRequestView, ApiError> {
    let input = NamedRequestCopy {
        id: id.into(),
        name: None,
        collection: None,
    };
    client::request(Method::POST, &format!("{BASE}/copy"), body(&input)).await
}

pub async fn delete(id: &str) -> Result<(), ApiError> {
    client::request_opt::<serde_json::Value>(Method::DELETE, &format!("{BASE}/{id}"), None)
        .await
        .map(|_| ())
}

pub async fn versions(id: &str) -> Result<Vec<NamedRequestVersion>, ApiError> {
    client::request_all(&format!("{BASE}/{id}/versions")).await
}

pub async fn test(id: &str, input: &NamedRequestTest) -> Result<NamedRequestResult, ApiError> {
    client::request(Method::POST, &format!("{BASE}/{id}/test"), body(input)).await
}

/// Which calls a page of the journal keeps; empty = all.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CallFilter {
    /// `""`, `true` (writes) or `false` (reads).
    pub writes: String,
    pub system: String,
    /// `flow:<id>`, `pipeline:<key>`, `user:<id>`.
    pub source: String,
    pub collection: String,
    pub request: String,
    /// `""`, `true` (failed) or `false` (ended well).
    pub failed: String,
    /// RFC 3339.
    pub from: String,
}

/// One page of the journal, the latest calls first.
pub async fn calls(
    f: &CallFilter,
    limit: i64,
    offset: i64,
) -> Result<Paginated<ExternalCall>, ApiError> {
    let (limit, offset) = (limit.to_string(), offset.to_string());
    let query = client::filter_query(&[
        ("writes", Some(&f.writes)),
        ("system", Some(&f.system)),
        ("source", Some(&f.source)),
        ("collection", Some(&f.collection)),
        ("request", Some(&f.request)),
        ("failed", Some(&f.failed)),
        ("from", Some(&f.from)),
        ("limit", Some(&limit)),
        ("offset", Some(&offset)),
    ]);
    client::request(Method::GET, &format!("/api/v1/external-calls{query}"), None).await
}
