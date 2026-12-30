//! Data pipelines API (pipelines.md D571–D578): tables, pipelines, chained runs
//! and connectors.

use pnex_core::connectors::{Connector, ConnectorInput, ConnectorSecret, ConnectorTest};
use std::time::Duration;

use futures::StreamExt;
use pnex_core::datasets::{
    Dataset, DatasetInput, DatasetProfile, DatasetSample, DatasetTransaction, DatasetUpload,
    DatasetUploadInput,
};
use pnex_core::pipelines::{
    Build, BuildInput, BuildPlan, BuildTargetKind, DatasetLineage, Pipeline, PipelineCheck,
    PipelineProbeResult, PipelineRun, PipelineVersion,
};
use pnex_core::Paginated;
use reqwest::Method;
use serde_json::json;

use crate::api::client;
use crate::api::error::ApiError;
use crate::api::media::urlencode;

/// An org pipeline by id, or a pack pipeline by its ref `<pack>/<key>`:
/// the pack routes mirror the org ones.
fn pipeline_path(id: &str) -> String {
    match id.split_once('/') {
        Some((pack, key)) => format!(
            "/api/v1/pipelines/packs/{}/{}",
            urlencode(pack),
            urlencode(key)
        ),
        None => format!("/api/v1/pipelines/{}", urlencode(id)),
    }
}

fn table_path(id: &str) -> String {
    format!("/api/v1/datasets/{}", urlencode(id))
}

fn connector_path(id: &str) -> String {
    format!("/api/v1/connectors/{}", urlencode(id))
}

async fn delete_at(path: &str) -> Result<(), ApiError> {
    client::request_opt::<serde_json::Value>(Method::DELETE, path, None)
        .await
        .map(|_| ())
}

/// `label`: D218 filter (`name` or `name:value`), empty = all.
pub async fn list(label: &str) -> Result<Vec<Pipeline>, ApiError> {
    let query = client::filter_query(&[("label", Some(label))]);
    client::request_all(&format!("/api/v1/pipelines{query}")).await
}

pub async fn get(id: &str) -> Result<Pipeline, ApiError> {
    client::request(Method::GET, &pipeline_path(id), None).await
}

pub async fn create(name: &str, document: &str) -> Result<Pipeline, ApiError> {
    let body = json!({ "name": name, "document": document });
    client::request(Method::POST, "/api/v1/pipelines", Some(body)).await
}

/// 400 = `pipeline-document-invalid`, with its violations.
pub async fn validate(document: &str) -> Result<PipelineCheck, ApiError> {
    let body = json!({ "document": document });
    client::request(Method::POST, "/api/v1/pipelines/validate", Some(body)).await
}

/// 409 when saved in between.
/// Reads `document` up to the step that outputs `step`, on one row, without writes (D944).
/// `pipeline_id`: the saved pipeline whose kept base a preview of objects compares to.
pub async fn probe(
    document: &str,
    step: &str,
    pipeline_id: Option<&str>,
) -> Result<PipelineProbeResult, ApiError> {
    let body = json!({ "document": document, "step": step, "pipeline_id": pipeline_id });
    client::request(Method::POST, "/api/v1/pipelines/probe", Some(body)).await
}

pub async fn update(id: &str, document: &str, expected_version: i32) -> Result<Pipeline, ApiError> {
    let body = json!({ "document": document, "expected_version": expected_version });
    client::request(Method::PUT, &pipeline_path(id), Some(body)).await
}

pub async fn delete(id: &str) -> Result<(), ApiError> {
    delete_at(&pipeline_path(id)).await
}

pub async fn versions(id: &str) -> Result<Vec<PipelineVersion>, ApiError> {
    client::request_all(&format!("{}/versions", pipeline_path(id))).await
}

/// One run, with the steps it journaled (D944).
pub async fn run(id: &str, run_id: &str) -> Result<PipelineRun, ApiError> {
    let path = format!("{}/runs/{run_id}", pipeline_path(id));
    client::request(Method::GET, &path, None).await
}

/// The steps a run journaled, for both kinds of pipelines: a pack run is
/// read as its journal line.
pub async fn run_steps(
    id: &str,
    run_id: &str,
) -> Result<Vec<pnex_core::ingest::IngestStepView>, ApiError> {
    if !id.contains('/') {
        return Ok(run(id, run_id).await?.steps);
    }
    let path = format!("{}/runs/{run_id}", pipeline_path(id));
    let d: pnex_core::pipelines::PipelineRunDetail =
        client::request(Method::GET, &path, None).await?;
    Ok(d.journal)
}

pub async fn runs(
    id: &str,
    limit: i64,
) -> Result<Paginated<pnex_core::pipelines::PipelineRunLine>, ApiError> {
    let path = format!("{}/runs?limit={limit}", pipeline_path(id));
    client::request(Method::GET, &path, None).await
}

/// Where a continuous pipeline stands.
pub async fn stream(id: &str) -> Result<pnex_core::pipelines::PipelineStream, ApiError> {
    client::request(Method::GET, &format!("{}/stream", pipeline_path(id)), None).await
}

/// Starts or stops a continuous pipeline.
pub async fn set_stream(
    id: &str,
    on: bool,
) -> Result<pnex_core::pipelines::PipelineStream, ApiError> {
    let act = if on { "start" } else { "stop" };
    let path = format!("{}/stream/{act}", pipeline_path(id));
    client::request(Method::POST, &path, None).await
}

/// The journal line of one run; empty once the run is purged.
pub async fn run_line(
    id: &str,
    run_id: &str,
) -> Result<Vec<pnex_core::pipelines::PipelineRunLine>, ApiError> {
    let path = format!("{}/runs?run_id={run_id}", pipeline_path(id));
    let page: Paginated<_> = client::request(Method::GET, &path, None).await?;
    Ok(page.results)
}

/// `GET /api/v1/pipelines/packs/{pack}/{key}`: a pack pipeline as shipped.
pub async fn pack(pipeline_ref: &str) -> Result<pnex_core::pipelines::PackPipeline, ApiError> {
    client::request(Method::GET, &pipeline_path(pipeline_ref), None).await
}

/// `GET /api/v1/pipelines/packs/{pack}/{key}/concurrency` (D1086).
pub async fn pack_concurrency(
    pipeline_ref: &str,
) -> Result<pnex_core::pipelines::PackConcurrency, ApiError> {
    let path = format!("{}/concurrency", pipeline_path(pipeline_ref));
    client::request(Method::GET, &path, None).await
}

/// `PUT …/concurrency`: `None` takes the document's back.
pub async fn lower_pack_concurrency(
    pipeline_ref: &str,
    lowered: Option<pnex_core::pipeline::doc::Concurrency>,
) -> Result<pnex_core::pipelines::PackConcurrency, ApiError> {
    let path = format!("{}/concurrency", pipeline_path(pipeline_ref));
    let body = json!({ "concurrency": lowered });
    client::request(Method::PUT, &path, Some(body)).await
}

/// `GET /api/v1/pipelines/board` (§6.3): one page of the org and pack
/// pipelines with their state. Empty filters are left out.
pub async fn board(
    state: Option<pnex_core::pipelines::PipelineState>,
    q: &str,
    origin: Option<pnex_core::pipelines::PipelineOrigin>,
    label: &str,
    limit: i64,
    offset: i64,
) -> Result<pnex_core::pipelines::PipelineBoard, ApiError> {
    let word = |v: Option<serde_json::Value>| v.and_then(|v| v.as_str().map(str::to_string));
    let state = word(state.and_then(|s| serde_json::to_value(s).ok()));
    let origin = word(origin.and_then(|o| serde_json::to_value(o).ok()));
    let query = client::filter_query(&[
        ("state", state.as_deref()),
        ("q", Some(q)),
        ("origin", origin.as_deref()),
        ("label", Some(label)),
        ("limit", Some(&limit.to_string())),
        ("offset", Some(&offset.to_string())),
    ]);
    client::request(
        Method::GET,
        &format!("/api/v1/pipelines/board{query}"),
        None,
    )
    .await
}

/// One pipeline's board line (its state for a page's header): `None` when
/// it is not on the board.
pub async fn board_row(
    pipeline: &str,
) -> Result<Option<pnex_core::pipelines::PipelineBoardRow>, ApiError> {
    let page: pnex_core::pipelines::PipelineBoard = client::request(
        Method::GET,
        &format!(
            "/api/v1/pipelines/board?pipeline={}",
            crate::api::media::urlencode(pipeline)
        ),
        None,
    )
    .await?;
    Ok(page.results.into_iter().next())
}

/// Every pipeline of the packs the org installed, from the board.
pub async fn pack_pipelines() -> Result<Vec<pnex_core::pipelines::PipelineBoardRow>, ApiError> {
    client::request_all("/api/v1/pipelines/board?origin=pack").await
}

/// `GET /api/v1/pipelines/{id}/progress` (D1076).
pub async fn progress(id: &str) -> Result<pnex_core::pipelines::PipelineProgress, ApiError> {
    let path = format!("{}/progress", pipeline_path(id));
    client::request(Method::GET, &path, None).await
}

/// `GET /api/v1/pipelines/{id}/partitions`, from `offset` (D1078).
pub async fn partitions(
    id: &str,
    offset: usize,
) -> Result<Paginated<pnex_core::pipelines::PartitionProgress>, ApiError> {
    let path = format!("{}/partitions?limit=100&offset={offset}", pipeline_path(id));
    client::request(Method::GET, &path, None).await
}

/// `GET /api/v1/pipelines/{id}/coverage`, the latest periods at `step` (D1081).
pub async fn coverage(
    id: &str,
    step: Option<pnex_core::pipelines::CoverageStep>,
) -> Result<pnex_core::pipelines::PipelineCoverage, ApiError> {
    let step = step
        .and_then(|s| serde_json::to_value(s).ok())
        .and_then(|v| v.as_str().map(|s| format!("?step={s}")))
        .unwrap_or_default();
    let path = format!("{}/coverage{step}", pipeline_path(id));
    client::request(Method::GET, &path, None).await
}

/// `GET /api/v1/pipelines/{id}/errors` (D1083).
pub async fn errors(id: &str) -> Result<pnex_core::pipelines::PipelineErrors, ApiError> {
    let path = format!("{}/errors", pipeline_path(id));
    client::request(Method::GET, &path, None).await
}

/// `POST /api/v1/pipelines/{id}/items/retry`: every failed item (D1083).
pub async fn retry(id: &str) -> Result<pnex_core::pipelines::ItemsRetried, ApiError> {
    let path = format!("{}/items/retry", pipeline_path(id));
    client::request(Method::POST, &path, Some(json!({}))).await
}

/// `None` stops the schedule.
pub async fn schedule(
    id: &str,
    recurrence: Option<serde_json::Value>,
) -> Result<Pipeline, ApiError> {
    let path = format!("{}/schedule", pipeline_path(id));
    let body = json!({ "recurrence": recurrence });
    client::request(Method::PUT, &path, Some(body)).await
}

pub async fn plan(kind: BuildTargetKind, id: &str) -> Result<BuildPlan, ApiError> {
    let path = format!(
        "/api/v1/data-builds/plan?target_kind={}&target_id={}",
        kind.wire(),
        urlencode(id)
    );
    client::request(Method::GET, &path, None).await
}

pub async fn start_build(target_kind: BuildTargetKind, target_id: &str) -> Result<Build, ApiError> {
    let body = BuildInput {
        target_kind,
        target_id: target_id.to_string(),
    };
    client::request(
        Method::POST,
        "/api/v1/data-builds",
        Some(serde_json::to_value(body).unwrap_or_default()),
    )
    .await
}

pub async fn build(id: &str) -> Result<Build, ApiError> {
    let path = format!("/api/v1/data-builds/{}", urlencode(id));
    client::request(Method::GET, &path, None).await
}

pub async fn builds(limit: i64, offset: i64) -> Result<Paginated<Build>, ApiError> {
    let path = format!("/api/v1/data-builds?limit={limit}&offset={offset}");
    client::request(Method::GET, &path, None).await
}

/// Tables of the org; `label` filters (D218).
pub async fn tables(label: &str) -> Result<Vec<Dataset>, ApiError> {
    let query = client::filter_query(&[("label", Some(label))]);
    client::request_all(&format!("/api/v1/datasets{query}")).await
}

pub async fn table(id: &str) -> Result<Dataset, ApiError> {
    client::request(Method::GET, &table_path(id), None).await
}

pub async fn create_table(name: &str) -> Result<Dataset, ApiError> {
    let body = DatasetInput {
        name: name.to_string(),
    };
    client::request(
        Method::POST,
        "/api/v1/datasets",
        Some(serde_json::to_value(body).unwrap_or_default()),
    )
    .await
}

pub async fn delete_table(id: &str) -> Result<(), ApiError> {
    delete_at(&table_path(id)).await
}

pub async fn sample(id: &str, as_of: Option<&str>) -> Result<DatasetSample, ApiError> {
    let at = as_of
        .map(|t| format!("&as_of={}", urlencode(t)))
        .unwrap_or_default();
    let path = format!("{}/sample?limit=50{at}", table_path(id));
    client::request(Method::GET, &path, None).await
}

pub async fn versions_of_table(
    id: &str,
    limit: i64,
) -> Result<Paginated<DatasetTransaction>, ApiError> {
    let path = format!("{}/transactions?limit={limit}", table_path(id));
    client::request(Method::GET, &path, None).await
}

pub async fn lineage(id: &str) -> Result<DatasetLineage, ApiError> {
    let path = format!("{}/lineage", table_path(id));
    client::request(Method::GET, &path, None).await
}

pub async fn profile(id: &str) -> Result<DatasetProfile, ApiError> {
    let path = format!("{}/profile", table_path(id));
    client::request(Method::GET, &path, None).await
}

/// `None` stops the check.
pub async fn set_freshness(id: &str, max_age_hours: Option<i32>) -> Result<Dataset, ApiError> {
    let path = format!("{}/freshness", table_path(id));
    let body = json!({ "max_age_hours": max_age_hours });
    client::request(Method::PUT, &path, Some(body)).await
}

pub async fn set_compact_sort(id: &str, columns: Vec<String>) -> Result<Dataset, ApiError> {
    let path = format!("{}/compact-sort", table_path(id));
    client::request(Method::PUT, &path, Some(json!({ "columns": columns }))).await
}

/// Opens a compaction of the table now (D1117).
pub async fn compact_table(id: &str) -> Result<DatasetTransaction, ApiError> {
    let path = format!("{}/compactions", table_path(id));
    client::request(Method::POST, &path, None).await
}

/// A part stays well under the limit of a proxy on one request. A retry holds it twice.
pub(crate) const UPLOAD_PART_BYTES: usize = 32 * 1024 * 1024;
const PART_ATTEMPTS: u32 = 4;
/// Five minutes of failed polls: longer than a rollout.
const UPLOAD_POLL_FAILURES: u32 = 300;

fn may_pass_later(e: &ApiError) -> bool {
    e.status.is_none_or(|s| s >= 500)
}

pub(crate) async fn upload_part(path: &str, part: Vec<u8>) -> Result<(), ApiError> {
    let mut attempt = 1;
    loop {
        let sent =
            client::request_upload::<serde_json::Value>(Method::PUT, path, part.clone()).await;
        match sent {
            Ok(_) => return Ok(()),
            Err(e) if attempt < PART_ATTEMPTS && may_pass_later(&e) => {
                attempt += 1;
                crate::util::sleep(Duration::from_secs(2)).await;
            }
            Err(e) => return Err(e),
        }
    }
}

/// Sends a file in parts, then waits for its conversion. `sent` gets the bytes sent so
/// far. A failed conversion is the `failed` upload returned, not an error.
pub async fn upload_csv<S, B, E>(
    id: &str,
    delimiter: &str,
    mut file: S,
    mut sent: impl FnMut(u64),
) -> Result<DatasetUpload, ApiError>
where
    S: futures::Stream<Item = Result<B, E>> + Unpin,
    B: AsRef<[u8]>,
    E: std::fmt::Display,
{
    let uploads = format!("{}/uploads", table_path(id));
    let input = DatasetUploadInput {
        kind: None,
        delimiter: Some(delimiter.to_string()),
    };
    let body = Some(serde_json::to_value(input).unwrap_or_default());
    let upload: DatasetUpload = client::request(Method::POST, &uploads, body).await?;
    let path = format!("{uploads}/{}", upload.id);
    let (mut buffer, mut parts, mut total) = (Vec::new(), 0, 0u64);
    while let Some(chunk) = file.next().await {
        let chunk = chunk.map_err(|e| ApiError::new(e.to_string()))?;
        buffer.extend_from_slice(chunk.as_ref());
        while buffer.len() >= UPLOAD_PART_BYTES {
            let rest = buffer.split_off(UPLOAD_PART_BYTES);
            let part = std::mem::replace(&mut buffer, rest);
            parts += 1;
            total += part.len() as u64;
            upload_part(&format!("{path}/parts/{parts}"), part).await?;
            sent(total);
        }
    }
    // An empty file too is a part: the server says why it refuses it.
    if !buffer.is_empty() || parts == 0 {
        parts += 1;
        total += buffer.len() as u64;
        upload_part(&format!("{path}/parts/{parts}"), buffer).await?;
        sent(total);
    }
    let body = json!({ "parts": parts });
    let upload: DatasetUpload =
        client::request(Method::POST, &format!("{path}/complete"), Some(body)).await?;
    wait_upload(&path, upload, |u| u.state.ended()).await
}

/// Reads an upload until `ended`, through a server restart.
pub(crate) async fn wait_upload<T: serde::de::DeserializeOwned>(
    path: &str,
    mut upload: T,
    ended: impl Fn(&T) -> bool,
) -> Result<T, ApiError> {
    let mut failures = 0;
    while !ended(&upload) {
        crate::util::sleep(Duration::from_secs(1)).await;
        match client::request(Method::GET, path, None).await {
            Ok(now) => {
                upload = now;
                failures = 0;
            }
            Err(e) if may_pass_later(&e) && failures < UPLOAD_POLL_FAILURES => failures += 1,
            Err(e) => return Err(e),
        }
    }
    Ok(upload)
}

pub async fn connectors() -> Result<Vec<Connector>, ApiError> {
    client::request_all("/api/v1/connectors").await
}

pub async fn save_connector(
    id: Option<&str>,
    input: &ConnectorInput,
) -> Result<Connector, ApiError> {
    let body = Some(serde_json::to_value(input).unwrap_or_default());
    match id {
        Some(id) => client::request(Method::PUT, &connector_path(id), body).await,
        None => client::request(Method::POST, "/api/v1/connectors", body).await,
    }
}

pub async fn delete_connector(id: &str) -> Result<(), ApiError> {
    delete_at(&connector_path(id)).await
}

pub async fn test_connector(id: &str) -> Result<ConnectorTest, ApiError> {
    let path = format!("{}/test", connector_path(id));
    client::request(Method::POST, &path, None).await
}

/// A new secret for the connector, returned this once.
pub async fn connector_secret(id: &str) -> Result<ConnectorSecret, ApiError> {
    let path = format!("{}/secret", connector_path(id));
    client::request(Method::POST, &path, None).await
}

/// The lineage of a data object, one level each way (D1089).
pub async fn object_lineage(node: &str) -> Result<pnex_core::pipelines::ObjectLineage, ApiError> {
    let path = format!("/api/v1/lineage/{}", crate::api::media::urlencode(node));
    client::request(Method::GET, &path, None).await
}

/// Every neighbor of one group of a lineage, by name.
pub async fn lineage_neighbors(
    node: &str,
    direction: pnex_core::pipelines::LineageDirection,
    kind: pnex_core::pipelines::LineageKind,
) -> Result<Vec<pnex_core::pipelines::LineageNode>, ApiError> {
    let word = |v: serde_json::Value| v.as_str().unwrap_or_default().to_string();
    let path = format!(
        "/api/v1/lineage/{}/neighbors?direction={}&kind={}",
        crate::api::media::urlencode(node),
        word(json!(direction)),
        word(json!(kind)),
    );
    client::request_all(&path).await
}
