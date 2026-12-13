//! AI instructions of the org: prompts and skills (`controllers/ai_instructions.rs`,
//! ai-instructions.md D1171).

use pnex_core::agents::{Agent, AgentUpdate};
use pnex_core::ai_instructions::{
    Instruction, InstructionActivate, InstructionCreate, InstructionKind, InstructionTest,
    InstructionTestResult, InstructionUpdate, InstructionUses, InstructionVersion,
};
use pnex_core::Paginated;

use crate::api::client;
use crate::api::error::ApiError;

fn body<T: serde::Serialize>(input: &T) -> Result<serde_json::Value, ApiError> {
    serde_json::to_value(input).map_err(|e| ApiError::new(e.to_string()))
}

/// `label`: D218 filter (`name` or `name:value`), empty = all.
pub async fn list(
    kind: InstructionKind,
    limit: i64,
    offset: i64,
    label: &str,
    search: &str,
) -> Result<Paginated<Instruction>, ApiError> {
    let query = client::filter_query(&[
        ("kind", Some(kind.as_str())),
        ("label", Some(label)),
        ("search", Some(search)),
    ]);
    let sep = if query.is_empty() { '?' } else { '&' };
    client::request(
        reqwest::Method::GET,
        &format!("/api/v1/instructions{query}{sep}limit={limit}&offset={offset}"),
        None,
    )
    .await
}

/// Every prompt or skill of the org, all pages (pickers).
pub async fn list_all(kind: InstructionKind) -> Result<Vec<Instruction>, ApiError> {
    client::request_all(&format!("/api/v1/instructions?kind={}", kind.as_str())).await
}

pub async fn create(input: &InstructionCreate) -> Result<Instruction, ApiError> {
    client::request(
        reqwest::Method::POST,
        "/api/v1/instructions",
        Some(body(input)?),
    )
    .await
}

pub async fn get(id: &str) -> Result<Instruction, ApiError> {
    client::request(
        reqwest::Method::GET,
        &format!("/api/v1/instructions/{id}"),
        None,
    )
    .await
}

pub async fn update(id: &str, input: &InstructionUpdate) -> Result<Instruction, ApiError> {
    client::request(
        reqwest::Method::PATCH,
        &format!("/api/v1/instructions/{id}"),
        Some(body(input)?),
    )
    .await
}

pub async fn delete(id: &str) -> Result<(), ApiError> {
    client::request_opt::<()>(
        reqwest::Method::DELETE,
        &format!("/api/v1/instructions/{id}"),
        None,
    )
    .await?;
    Ok(())
}

pub async fn versions(id: &str) -> Result<Paginated<InstructionVersion>, ApiError> {
    client::request(
        reqwest::Method::GET,
        &format!("/api/v1/instructions/{id}/versions?limit=100&offset=0"),
        None,
    )
    .await
}

pub async fn uses(id: &str) -> Result<InstructionUses, ApiError> {
    client::request(
        reqwest::Method::GET,
        &format!("/api/v1/instructions/{id}/uses"),
        None,
    )
    .await
}

pub async fn test(id: &str, input: &InstructionTest) -> Result<InstructionTestResult, ApiError> {
    client::request(
        reqwest::Method::POST,
        &format!("/api/v1/instructions/{id}/test"),
        Some(body(input)?),
    )
    .await
}

pub async fn activate(id: &str, input: &InstructionActivate) -> Result<Instruction, ApiError> {
    client::request(
        reqwest::Method::POST,
        &format!("/api/v1/instructions/{id}/activate"),
        Some(body(input)?),
    )
    .await
}

/// A new version of an agent record, here to pin a skill (D711).
pub async fn update_agent(id: &str, input: &AgentUpdate) -> Result<Agent, ApiError> {
    client::request(
        reqwest::Method::PUT,
        &format!("/api/v1/agents/{id}"),
        Some(body(input)?),
    )
    .await
}
