//! Named requests on connectors (pipelines.md D1160–D1239) and the journal of the calls
//! to outside systems.

use pnex_core::external_calls::ExternalCall;
use pnex_core::named_query::{
    NamedQuery, NamedRequestCopy, NamedRequestResult, NamedRequestTest, NamedRequestUpdate,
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

/// `label`: D218 filter, empty = all; the requests of the packs carry none.
pub async fn list(label: &str, search: &str) -> Result<Vec<NamedRequestView>, ApiError> {
    let query = client::filter_query(&[("label", Some(label)), ("search", Some(search))]);
    client::request_all(&format!("{BASE}{query}")).await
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

/// One page of the journal, the latest calls first.
pub async fn calls(
    writes_only: bool,
    system: &str,
    limit: i64,
    offset: i64,
) -> Result<Paginated<ExternalCall>, ApiError> {
    let (limit, offset) = (limit.to_string(), offset.to_string());
    let query = client::filter_query(&[
        ("writes", writes_only.then_some("true")),
        ("system", Some(system)),
        ("limit", Some(&limit)),
        ("offset", Some(&offset)),
    ]);
    client::request(Method::GET, &format!("/api/v1/external-calls{query}"), None).await
}
