//! Detection rules (detection-rules.md D1453–D1462).

use pnex_core::detection::{
    CreateDetectionRule, DetectionCoverage, DetectionRule, DetectionRuleVersion, DetectionTest,
    DetectionTestResult, SwitchDetectionRules, SwitchedDetectionRules, UpdateDetectionRule,
};
use pnex_core::Paginated;
use reqwest::Method;
use serde_json::Value;

use super::client;
use super::error::ApiError;

const BASE: &str = "/api/v1/detection-rules";

fn body(v: &impl serde::Serialize) -> Option<Value> {
    Some(serde_json::to_value(v).unwrap_or_default())
}

/// One page: an org may hold thousands of rules. An empty filter keeps all.
pub async fn page(
    filters: &[(&str, &str)],
    page: i64,
    size: i64,
) -> Result<Paginated<DetectionRule>, ApiError> {
    let offset = (page * size).to_string();
    let size = size.to_string();
    let mut all: Vec<(&str, Option<&str>)> = filters.iter().map(|(k, v)| (*k, Some(*v))).collect();
    all.extend([("limit", Some(&*size)), ("offset", Some(&*offset))]);
    let query = client::filter_query(&all);
    client::request(Method::GET, &format!("{BASE}{query}"), None).await
}

pub async fn get(id: &str) -> Result<DetectionRule, ApiError> {
    client::request(Method::GET, &format!("{BASE}/{id}"), None).await
}

pub async fn create(document: String) -> Result<DetectionRule, ApiError> {
    client::request(Method::POST, BASE, body(&CreateDetectionRule { document })).await
}

pub async fn update(id: &str, expected: i32, document: String) -> Result<DetectionRule, ApiError> {
    let input = UpdateDetectionRule {
        expected_version_number: expected,
        document,
    };
    client::request(Method::PATCH, &format!("{BASE}/{id}"), body(&input)).await
}

/// Turns on, or off, every rule these filters keep; `expected`: how many the list shows.
pub async fn switch(
    filters: &[(&str, &str)],
    enabled: bool,
    expected_count: i64,
) -> Result<SwitchedDetectionRules, ApiError> {
    let all: Vec<(&str, Option<&str>)> = filters.iter().map(|(k, v)| (*k, Some(*v))).collect();
    let query = client::filter_query(&all);
    let input = SwitchDetectionRules {
        enabled,
        expected_count,
    };
    client::request(Method::POST, &format!("{BASE}/enable{query}"), body(&input)).await
}

pub async fn delete(id: &str) -> Result<(), ApiError> {
    client::request_opt::<Value>(Method::DELETE, &format!("{BASE}/{id}"), None)
        .await
        .map(|_| ())
}

pub async fn versions(id: &str) -> Result<Vec<DetectionRuleVersion>, ApiError> {
    client::request_all(&format!("{BASE}/{id}/versions")).await
}

pub async fn test(document: String, event: Value) -> Result<DetectionTestResult, ApiError> {
    let input = DetectionTest { document, event };
    client::request(Method::POST, &format!("{BASE}/test"), body(&input)).await
}

/// What the rules watch, technique by technique of ATT&CK.
pub async fn coverage() -> Result<DetectionCoverage, ApiError> {
    client::request(Method::GET, &format!("{BASE}/coverage"), None).await
}
