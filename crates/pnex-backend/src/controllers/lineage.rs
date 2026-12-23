//! Lineage API (pipeline-observation.md §3.16, D1089): the neighbors of one data
//! object, one level each way. Org from the principal (R1); `lineage:read`
//! applied by `OrgContext`, then each neighbor by its own read right (R2).

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::get;
use loco_rs::controller::format;
use loco_rs::prelude::*;
use pnex_core::err_codes;
use pnex_core::pipelines::{LineageDirection, LineageKind};

use crate::auth::OrgContext;
use crate::controllers::pagination::{self, PageParams};
use crate::services::lineage::{self, Rights};

pub fn routes() -> Routes {
    Routes::new()
        .prefix("/api/v1")
        .add("/lineage/{node}", get(one))
        .add("/lineage/{node}/neighbors", get(neighbors))
}

/// OpenAPI paths of this controller (merged by `crate::openapi::spec`).
pub fn openapi() -> utoipa::openapi::OpenApi {
    #[derive(utoipa::OpenApi)]
    #[openapi(paths(one, neighbors))]
    struct Doc;
    <Doc as utoipa::OpenApi>::openapi()
}

async fn rights(ctx: &AppContext, org: &OrgContext) -> Result<Rights> {
    let hidden_tables =
        crate::services::governance::hidden_datasets(&ctx.db, org.org.id, org.auth.user.id)
            .await
            .map_err(|_| Error::InternalServerError)?;
    Ok(Rights {
        pipelines: org.can("pipelines:read"),
        tables: org.can("datasets:read"),
        types: org.can("ontology:read"),
        flows: org.can("flows:read"),
        connectors: org.can("connectors:read"),
        hidden_tables,
    })
}

fn not_found() -> Result<Response> {
    Err(super::coded_error(
        StatusCode::NOT_FOUND,
        err_codes::LINEAGE_NODE_NOT_FOUND,
        "No such object in the org, or it cannot be read.",
        None,
    ))
}

/// `GET /api/v1/lineage/{node}`
#[utoipa::path(
    get,
    path = "/api/v1/lineage/{node}",
    tag = "lineage",
    operation_id = "lineage_get",
    summary = "Read the lineage of a data object",
    description = "The upstream and downstream of one object, one level, grouped by direction and sort: each group gives the neighbors the caller may read (the first 20, by name, with their state), their count, and how many others are hidden, never named. Edges come from the pipeline documents, the deployed flows and the lineage of transactions; pipelines that share a Table are neighbors through it, named in `via` when the caller may read it. A pipeline's lineage carries its last run. Requires `lineage:read`, plus the read right of the object's sort and of each neighbor's (`pipelines:read`, `datasets:read` and markings, `ontology:read`, `flows:read`, `connectors:read`).",
    params(("node" = String, Path, description = "`source:host:<host>`, `source:connector:<uuid>`, `pipeline:<id>` or `pipeline:<pack>/<key>`, `table:<uuid>`, `type:<key>` or `flow:<id>`, URL-encoded")),
    responses(
        (status = 200, body = pnex_core::pipelines::ObjectLineage),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`lineage-node-not-found`: no such object in the org, or the caller may not read it", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn one(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(node): Path<String>,
) -> Result<Response> {
    let rights = rights(&ctx, &org).await?;
    match lineage::lineage(&ctx.db, org.org.id, &node, &rights).await {
        Ok(Some(l)) => format::json(l),
        Ok(None) => not_found(),
        Err(e) => super::datasets::dataset_error(e),
    }
}

/// Which group of neighbors to page through.
#[derive(serde::Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
struct NeighborsQuery {
    #[param(value_type = pnex_core::pipelines::LineageDirection)]
    direction: Option<String>,
    #[param(value_type = pnex_core::pipelines::LineageKind)]
    kind: Option<String>,
    #[param(value_type = Option<i64>)]
    limit: Option<String>,
    #[param(value_type = Option<i64>)]
    offset: Option<String>,
}

/// `GET /api/v1/lineage/{node}/neighbors`
#[utoipa::path(
    get,
    path = "/api/v1/lineage/{node}/neighbors",
    tag = "lineage",
    operation_id = "lineage_neighbors",
    summary = "Page through a group of neighbors",
    description = "One group of the lineage of an object, by name, with the same rights as `GET /lineage/{node}`: only the neighbors the caller may read. Requires `lineage:read`. Paginated (`limit`/`offset`).",
    params(
        ("node" = String, Path, description = "The object, as in `GET /lineage/{node}`, URL-encoded"),
        NeighborsQuery
    ),
    responses(
        (status = 200, body = pnex_core::Paginated<pnex_core::pipelines::LineageNode>),
        (status = 400, description = "`field-required` or `field-invalid` on `direction` or `kind`", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`lineage-node-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn neighbors(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(node): Path<String>,
    Query(q): Query<NeighborsQuery>,
) -> Result<Response> {
    fn parse<T: serde::de::DeserializeOwned>(
        field: &str,
        v: Option<&str>,
    ) -> std::result::Result<T, Response> {
        let Some(v) = v else {
            return Err(super::field_error(field, "required"));
        };
        serde_json::from_value(serde_json::Value::String(v.into()))
            .map_err(|_| super::field_error(field, "invalid"))
    }
    let direction: LineageDirection = match parse("direction", q.direction.as_deref()) {
        Ok(d) => d,
        Err(r) => return Ok(r),
    };
    let kind: LineageKind = match parse("kind", q.kind.as_deref()) {
        Ok(k) => k,
        Err(r) => return Ok(r),
    };
    let page = PageParams::from(q.limit.as_deref(), q.offset.as_deref());
    let rights = rights(&ctx, &org).await?;
    let read = lineage::group(
        &ctx.db,
        org.org.id,
        &node,
        &rights,
        direction,
        kind,
        page.limit,
        page.offset,
    );
    match read.await {
        Ok(Some((count, rows))) => {
            let filters = vec![
                (
                    "direction".to_string(),
                    q.direction.clone().unwrap_or_default(),
                ),
                ("kind".to_string(), q.kind.clone().unwrap_or_default()),
            ];
            let path = format!(
                "/api/v1/lineage/{}/neighbors",
                crate::controllers::pagination::urlencode(&node)
            );
            format::json(pagination::envelope(&path, &filters, page, count, rows))
        }
        Ok(None) => not_found(),
        Err(e) => super::datasets::dataset_error(e),
    }
}
