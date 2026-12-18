use super::*;

// ─────────────────────────── POST /flows ───────────────────────────

/// `POST /api/v1/flows` — creates the flow **and its version 1** (one transaction).
/// No runtime effect: the flow stays `draft` until deploy.
#[utoipa::path(
    post,
    path = "/api/v1/flows",
    tag = "flows",
    operation_id = "flows_create",
    summary = "Create a flow",
    description = "Creates the flow and its version 1 in one transaction. No runtime effect: the flow stays `draft` until deployed. Requires owner, admin or member role. Graph secret references are checked against the vault: 403/404 vault error codes as on `/secrets`.",
    request_body = pnex_core::CreateFlow,
    responses(
        (status = 201, body = pnex_core::Flow),
        (status = 400, description = "`field-invalid` (`errors.fields`: `name`, `device_id`) or `flow-invalid` (`errors.violations`: graph violations)", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
pub(super) async fn create(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Json(params): Json<pnex_core::CreateFlow>,
) -> Result<Response> {
    let ring = crate::services::secrets::Keyring::from_config(&ctx.config).ok();
    if let Some(refused) =
        crate::controllers::key_refused(&ctx.db, "flows", org.org.id, params.key.as_deref()).await?
    {
        return Ok(refused);
    }
    let (flow, version, graph) = match crate::services::flow::create_flow(
        &ctx.db,
        org.org.id,
        params.key.as_deref(),
        &params.name,
        &params.graph,
        params.device_id,
        &pnex_core::provenance::Provenance::manual(org.auth.user.id),
        params.note,
        &graph_writer(&org, ring.as_ref()),
    )
    .await
    {
        Ok(v) => v,
        Err(e) => return flow_write_error_result(e),
    };
    Ok((
        StatusCode::CREATED,
        format::json(flow_dto(flow, (graph, Vec::new()), version, None)),
    )
        .into_response())
}

/// Vault rights of the acting user on a graph save (D117).
fn graph_writer<'a>(
    org: &OrgContext,
    ring: Option<&'a crate::services::secrets::Keyring>,
) -> crate::services::secrets::flow::GraphWriter<'a> {
    crate::services::secrets::flow::GraphWriter {
        ring,
        user_id: Some(org.auth.user.id),
        can_write_secrets: org.can("secrets:write"),
    }
}

/// Write errors: vault ones answer like `/secrets` (404 / 403 codes).
fn flow_write_error_result(e: crate::services::flow::FlowWriteError) -> Result<Response> {
    match e {
        crate::services::flow::FlowWriteError::Secret(e) => {
            crate::controllers::secrets::store_error(e)
        }
        e => Ok(flow_write_error_response(e)),
    }
}

// ─────────────────────────── GET /flows ───────────────────────────

#[derive(Debug, Default, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub(super) struct ListFlowsQuery {
    /// Case-insensitive substring of the flow name.
    search: Option<String>,
    /// `draft`, `deployed` or `stopped`.
    status: Option<String>,
    /// D42: effective label (`name` or `name:value`, several comma-separated terms all required, inherited included).
    label: Option<String>,
    #[param(value_type = Option<i64>)]
    limit: Option<String>,
    #[param(value_type = Option<i64>)]
    offset: Option<String>,
}

/// `GET /api/v1/flows` — the org's flows, paginated (D14), filters
/// `search` (name) and `status`.
#[utoipa::path(
    get,
    path = "/api/v1/flows",
    tag = "flows",
    operation_id = "flows_list",
    summary = "List the flows of the organisation",
    description = "Paginated summaries (no graph), newest first. Filters: `search` (name contains), `status` (`draft`/`deployed`/`stopped`), `label` (effective label).",
    params(ListFlowsQuery),
    responses(
        (status = 200, body = pnex_core::Paginated<pnex_core::FlowSummary>),
        (status = 400, description = "`field-invalid`: invalid `label` filter", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
pub(super) async fn list(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Query(q): Query<ListFlowsQuery>,
) -> Result<Response> {
    let page = pagination::PageParams::from(q.limit.as_deref(), q.offset.as_deref());
    let mut query = flows::Entity::find()
        .filter(flows::Column::OrgId.eq(org.org.id))
        .order_by_desc(flows::Column::Id);
    if let Some(status) = q.status.as_deref().filter(|s| !s.is_empty()) {
        query = query.filter(flows::Column::Status.eq(status));
    }
    // Search, COUNT and LIMIT/OFFSET in SQL (org-scoped).
    if let Some(pat) = pagination::sql_search_pattern(q.search.as_deref()) {
        query = query.filter(pagination::sql_contains(
            (flows::Entity, flows::Column::Name),
            &pat,
        ));
    }
    // D42: effective label filter.
    match pagination::label_ids(
        &ctx.db,
        org.org.id,
        q.label.as_deref(),
        pnex_core::resources::KIND_FLOW,
    )
    .await
    {
        Ok(None) => {}
        Ok(Some(ids)) => {
            query = query.filter(flows::Column::Id.is_in(pagination::parse_ids::<i64>(&ids)));
        }
        Err(resp) => return Ok(resp),
    }
    let (count, page_rows) = pagination::sql_page(&ctx.db, query, page)
        .await
        .map_err(|_| Error::InternalServerError)?;

    // Bulk hydration (no N+1): latest + deployed number per flow.
    let ids: Vec<i64> = page_rows.iter().map(|f| f.id).collect();
    let latest: std::collections::HashMap<i64, i64> = flow_versions::Entity::find()
        .select_only()
        .column(flow_versions::Column::FlowId)
        .column_as(flow_versions::Column::VersionNumber.max(), "latest")
        .filter(flow_versions::Column::FlowId.is_in(ids.clone()))
        .group_by(flow_versions::Column::FlowId)
        .into_tuple::<(i64, i64)>()
        .all(&ctx.db)
        .await
        .unwrap_or_default()
        .into_iter()
        .collect();
    let deployed_ids: Vec<i64> = page_rows
        .iter()
        .filter_map(|f| f.deployed_version_id)
        .collect();
    let deployed_numbers: std::collections::HashMap<i64, i64> = if deployed_ids.is_empty() {
        Default::default()
    } else {
        flow_versions::Entity::find()
            .filter(flow_versions::Column::Id.is_in(deployed_ids))
            .all(&ctx.db)
            .await
            .map_err(|_| Error::InternalServerError)?
            .into_iter()
            .map(|v| (v.id, v.version_number))
            .collect()
    };
    // One grouped read for the whole org (D1100), never one per flow.
    let mut usage = crate::services::flow_usage::totals_by_flow(&ctx, org.org.id).await;
    let results: Vec<pnex_core::FlowSummary> = page_rows
        .into_iter()
        .map(|f| {
            let latest_n = latest.get(&f.id).copied().unwrap_or(0);
            let deployed_n = f
                .deployed_version_id
                .and_then(|id| deployed_numbers.get(&id).copied());
            let id = f.id;
            pnex_core::FlowSummary {
                usage_7d: usage.remove(&id),
                ..summary_dto(f, latest_n, deployed_n)
            }
        })
        .collect();

    let mut filters = Vec::new();
    if let Some(s) = q.search.as_deref().filter(|s| !s.is_empty()) {
        filters.push(("search".to_string(), s.to_string()));
    }
    if let Some(s) = q.status.as_deref().filter(|s| !s.is_empty()) {
        filters.push(("status".to_string(), s.to_string()));
    }
    if let Some(l) = q.label.as_deref().filter(|l| !l.is_empty()) {
        filters.push(("label".to_string(), l.to_string()));
    }
    Ok(format::json(pagination::envelope(
        "/api/v1/flows",
        &filters,
        page,
        count,
        results,
    ))
    .into_response())
}

// ─────────────────────────── GET /flows/{id} ───────────────────────────

/// `GET /api/v1/flows/{id}/usage` — consumption of the flow's functions (D1100).
#[utoipa::path(
    get,
    path = "/api/v1/flows/{id}/usage",
    tag = "flows",
    operation_id = "flows_usage",
    summary = "Consumption of a flow",
    description = "CPU time, calls and memory peak of the flow's functions over the last 7 days, with hourly points. `totals` is null without data or without a telemetry store. Any member who reads flows.",
    params(("id" = i64, Path, description = "Flow id")),
    responses(
        (status = 200, body = pnex_core::FlowUsage),
        (status = 404, description = "Flow not found in this organisation", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
pub(super) async fn usage(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<i64>,
) -> Result<Response> {
    if find_flow(&ctx.db, &org, id).await?.is_none() {
        return Err(Error::NotFound);
    }
    format::json(crate::services::flow_usage::flow_usage(&ctx, org.org.id, id).await)
}

/// `GET /api/v1/flows/{id}/llm-usage` — LLM consumption of the flow's nodes.
#[utoipa::path(
    get,
    path = "/api/v1/flows/{id}/llm-usage",
    tag = "flows",
    operation_id = "flows_llm_usage",
    summary = "LLM consumption of a flow",
    description = "Calls, tokens and estimated cost of the flow's LLM nodes per node, provider and currency, over the last `days` (default 7). Any member who reads flows.",
    params(("id" = i64, Path, description = "Flow id"), crate::controllers::ai::LlmUsageQuery),
    responses(
        (status = 200, body = pnex_core::LlmUsageSummary),
        (status = 400, description = "`field-invalid` on `days`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "Flow not found in this organisation", body = crate::openapi::ErrorDetail),
        (status = 503, description = "`llm-usage-unavailable`: no telemetry store", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
pub(super) async fn llm_usage(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<i64>,
    Query(q): Query<crate::controllers::ai::LlmUsageQuery>,
) -> Result<Response> {
    if find_flow(&ctx.db, &org, id).await?.is_none() {
        return Err(Error::NotFound);
    }
    crate::controllers::ai::usage_response(&ctx, org.org.id, &q, 7, Some(id)).await
}

/// `GET /api/v1/flows/{id}` — detail + graph of the latest version.
#[utoipa::path(
    get,
    path = "/api/v1/flows/{id}",
    tag = "flows",
    operation_id = "flows_get",
    summary = "Get a flow",
    description = "Flow with the graph of its latest saved version (which may differ from the deployed one, see `deployed_version_number`).",
    params(("id" = i64, Path, description = "Flow id")),
    responses(
        (status = 200, body = pnex_core::Flow),
        (status = 404, description = "Flow not found in this organisation", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
pub(super) async fn detail(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<i64>,
) -> Result<Response> {
    let Some(flow) = find_flow(&ctx.db, &org, id).await? else {
        return Err(Error::NotFound);
    };
    let latest = latest_version(&ctx.db, flow.id).await?;
    let latest_number = latest.as_ref().map(|v| v.version_number).unwrap_or(0);
    let graph = latest
        .map(|v| pnex_core::flow::read_graph(&v.graph))
        .unwrap_or_default();
    let deployed_number = deployed_number_of(&ctx.db, flow.deployed_version_id).await?;
    Ok(format::json(flow_dto(flow, graph, latest_number, deployed_number)).into_response())
}

// ─────────────────────────── PATCH /flows/{id} ───────────────────────────

/// `PATCH /api/v1/flows/{id}` — saves a **new version**
/// (append-only). 409 if `expected_version_number` ≠ current version.
/// No runtime reload — execution only changes at deploy.
#[utoipa::path(
    patch,
    path = "/api/v1/flows/{id}",
    tag = "flows",
    operation_id = "flows_update",
    summary = "Save a new flow version",
    description = "Appends a new version (append-only history), optionally renaming the flow. Optimistic concurrency: `expected_version_number` must equal the current latest version, else 409 `flow-stale-version` with `args.expected`/`args.current`. Never touches the runtime: execution changes only on deploy. Requires owner, admin or member role. Graph secret references are checked against the vault: 403/404 vault error codes as on `/secrets`.",
    params(("id" = i64, Path, description = "Flow id")),
    request_body = pnex_core::UpdateFlow,
    responses(
        (status = 200, description = "Saved; `deployed_version_number` is always null in this answer", body = pnex_core::Flow),
        (status = 400, description = "`field-invalid` (`errors.fields`: `name`, `device_id`) or `flow-invalid` (`errors.violations`: graph violations)", body = crate::openapi::ErrorDetail),
        (status = 404, description = "Flow not found in this organisation", body = crate::openapi::ErrorDetail),
        (status = 409, description = "Stale version (`flow-stale-version`)", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
pub(super) async fn update(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<i64>,
    Json(params): Json<pnex_core::UpdateFlow>,
) -> Result<Response> {
    let Some(flow) = find_flow(&ctx.db, &org, id).await? else {
        return Err(Error::NotFound);
    };
    let ring = crate::services::secrets::Keyring::from_config(&ctx.config).ok();
    let (flow, version, graph) = match crate::services::flow::append_version(
        &ctx.db,
        &flow,
        params.expected_version_number,
        &params.graph,
        params.name,
        &pnex_core::provenance::Provenance::manual(org.auth.user.id),
        params.note,
        &graph_writer(&org, ring.as_ref()),
    )
    .await
    {
        Ok(v) => v,
        Err(e) => return flow_write_error_result(e),
    };
    Ok(format::json(flow_dto(flow, (graph, Vec::new()), version, None)).into_response())
}

// ─────────────────────────── DELETE /flows/{id} ───────────────────────────

/// `DELETE /api/v1/flows/{id}` — 204; versions deleted by cascade. If the
/// flow was deployed, the artifact is reprojected without it (runtime reloaded)
/// — **best-effort**: the row is already deleted, a reload failure
/// can no longer undo the delete, the API answers 204 and the problem is
/// logged (never a 503 "the flow is gone but the response says otherwise").
#[utoipa::path(
    delete,
    path = "/api/v1/flows/{id}",
    tag = "flows",
    operation_id = "flows_delete",
    summary = "Delete a flow",
    description = "Deletes the flow, its versions, organisation-layer links and dedicated secrets. If it was deployed, the runtime is reloaded without it (best effort: a reload failure is logged, the answer stays 204) and regulated devices get their configuration cleared. Requires owner, admin or member role.",
    params(("id" = i64, Path, description = "Flow id")),
    responses(
        (status = 204, description = "Deleted"),
        (status = 404, description = "Flow not found in this organisation", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
pub(super) async fn delete(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<i64>,
) -> Result<Response> {
    if find_flow(&ctx.db, &org, id).await?.is_none() {
        return Err(Error::NotFound);
    }
    // Same per-org lock as deploy/stop: a delete racing a deploy of the
    // same org must not interleave its reprojection with the gate.
    let lock = super::lifecycle::lock_org_deploys(&ctx, org.org.id).await?;
    let res = delete_locked(&ctx, &org, id).await;
    lock.release().await;
    res
}

async fn delete_locked(ctx: &AppContext, org: &OrgContext, id: i64) -> Result<Response> {
    let Some(flow) = find_flow(&ctx.db, org, id).await? else {
        return Err(Error::NotFound);
    };
    let was_deployed = flow.deployed_version_id.is_some();
    // Devices regulated by THIS flow: captured BEFORE the delete — the FK
    // cascade erases the projection rows and the sync can no longer
    // guess them; they are the ones that will receive the clear (`[]`).
    let cast_targets: Vec<i64> = crate::models::_entities::regulator_configs::Entity::find()
        .filter(crate::models::_entities::regulator_configs::Column::FlowId.eq(flow.id))
        .all(&ctx.db)
        .await
        .unwrap_or_default()
        .iter()
        .map(|r| r.device_registry_id)
        .collect();
    // Removal ack key: meta of the deleted flow (the runtime will emit
    // `flow_stopped` for it) — captured BEFORE the cascade that erases its
    // deployed version (empty meta trap, same school as stop).
    // A stopped flow keeps its deployed version but is not running: the
    // runtime never emits `flow_stopped` for it, so waiting for that ack
    // only burned the reload timeout on every delete.
    let running = flow.status == pnex_core::FLOW_STATUS_DEPLOYED;
    let ack_meta = if was_deployed && running {
        deployed_meta(&ctx.db, &flow).await?
    } else {
        None
    };
    // D42: symmetric purge of the organization layer before the delete.
    crate::services::resources::purge_for(
        &ctx.db,
        org.org.id,
        pnex_core::resources::KIND_FLOW,
        &flow.id.to_string(),
    )
    .await
    .map_err(|_| Error::InternalServerError)?;
    // Usages + dedicated secrets of the flow (lot S5).
    if let Err(e) = crate::services::secrets::flow::release(&ctx.db, org.org.id, flow.id).await {
        tracing::error!(flow_id = flow.id, error = %e, "flow secrets release failed");
        return Err(Error::InternalServerError);
    }
    flows::Entity::delete_by_id(flow.id)
        .exec(&ctx.db)
        .await
        .map_err(|_| Error::InternalServerError)?;
    if was_deployed {
        if let Err(e) = reproject_and_cast_extra(ctx, org.org.id, &cast_targets, ack_meta).await {
            tracing::error!(
                flow_id = flow.id,
                "flow deleted but runtime reload failed: {e}"
            );
        }
    }
    tracing::info!(flow_id = flow.id, "flow deleted");
    Ok(StatusCode::NO_CONTENT.into_response())
}

// ─────────────────────────── GET /flows/{id}/versions ───────────────────────────

/// `GET /api/v1/flows/{id}/versions` — append-only history, paginated (D14),
/// from the most recent to the oldest.
#[utoipa::path(
    get,
    path = "/api/v1/flows/{id}/versions",
    tag = "flows",
    operation_id = "flows_versions_list",
    summary = "List the versions of a flow",
    description = "Paginated version history, newest first, without graphs. `deployed` marks the deployed version.",
    params(("id" = i64, Path, description = "Flow id"), VersionsQuery),
    responses(
        (status = 200, body = pnex_core::Paginated<pnex_core::FlowVersionSummary>),
        (status = 404, description = "Flow not found in this organisation", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
pub(super) async fn versions(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<i64>,
    Query(q): Query<VersionsQuery>,
) -> Result<Response> {
    let Some(flow) = find_flow(&ctx.db, &org, id).await? else {
        return Err(Error::NotFound);
    };
    let page = pagination::PageParams::from(q.limit.as_deref(), q.offset.as_deref());
    // COUNT + one page in SQL, without the (large) graph column.
    let base = flow_versions::Entity::find().filter(flow_versions::Column::FlowId.eq(flow.id));
    let count = sea_orm::PaginatorTrait::count(base.clone(), &ctx.db)
        .await
        .map_err(|_| Error::InternalServerError)? as i64;
    #[derive(sea_orm::FromQueryResult)]
    struct Row {
        id: i64,
        version_number: i64,
        note: Option<String>,
        created_at: sea_orm::prelude::DateTimeWithTimeZone,
        source_ref: String,
        ai_generated: bool,
        ai_model: Option<String>,
        approved_by: Option<i64>,
        approved_at: Option<sea_orm::prelude::DateTimeWithTimeZone>,
    }
    let rows: Vec<Row> = base
        .select_only()
        .column(flow_versions::Column::Id)
        .column(flow_versions::Column::VersionNumber)
        .column(flow_versions::Column::Note)
        .column(flow_versions::Column::CreatedAt)
        .column(flow_versions::Column::SourceRef)
        .column(flow_versions::Column::AiGenerated)
        .column(flow_versions::Column::AiModel)
        .column(flow_versions::Column::ApprovedBy)
        .column(flow_versions::Column::ApprovedAt)
        .order_by_desc(flow_versions::Column::VersionNumber)
        .offset(page.offset as u64)
        .limit(page.limit as u64)
        .into_model::<Row>()
        .all(&ctx.db)
        .await
        .map_err(|_| Error::InternalServerError)?;
    let results: Vec<pnex_core::FlowVersionSummary> = rows
        .into_iter()
        .map(|v| pnex_core::FlowVersionSummary {
            id: v.id,
            version_number: v.version_number,
            provenance: crate::version_provenance!(v),
            note: v.note,
            deployed: flow.deployed_version_id == Some(v.id),
            created_at: v.created_at.to_rfc3339(),
        })
        .collect();
    Ok(format::json(pagination::envelope(
        &format!("/api/v1/flows/{id}/versions"),
        &[],
        page,
        count,
        results,
    ))
    .into_response())
}

#[derive(Debug, Default, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub(super) struct VersionsQuery {
    #[param(value_type = Option<i64>)]
    limit: Option<String>,
    #[param(value_type = Option<i64>)]
    offset: Option<String>,
}

// ─────────────────────────── GET /flows/{id}/versions/{n} ───────────────────────────

/// `GET /api/v1/flows/{id}/versions/{n}` — graph of a given version
/// (rollback or audit).
#[utoipa::path(
    get,
    path = "/api/v1/flows/{id}/versions/{version_number}",
    tag = "flows",
    operation_id = "flows_versions_get",
    summary = "Get one flow version",
    description = "One version with its graph (audit or rollback preview).",
    params(("id" = i64, Path, description = "Flow id"), ("version_number" = i64, Path, description = "Version number")),
    responses(
        (status = 200, body = pnex_core::FlowVersionDetail),
        (status = 404, description = "Flow or version not found", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
pub(super) async fn version_detail(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path((id, n)): Path<(i64, i64)>,
) -> Result<Response> {
    let Some(flow) = find_flow(&ctx.db, &org, id).await? else {
        return Err(Error::NotFound);
    };
    let Some(version) = flow_versions::Entity::find()
        .filter(flow_versions::Column::FlowId.eq(flow.id))
        .filter(flow_versions::Column::VersionNumber.eq(n))
        .one(&ctx.db)
        .await
        .map_err(|_| Error::InternalServerError)?
    else {
        return Err(Error::NotFound);
    };
    let (graph, unreadable_nodes) = pnex_core::flow::read_graph(&version.graph);
    Ok(format::json(pnex_core::FlowVersionDetail {
        id: version.id,
        version_number: version.version_number,
        provenance: crate::version_provenance!(version),
        note: version.note,
        deployed: flow.deployed_version_id == Some(version.id),
        created_at: version.created_at.to_rfc3339(),
        graph,
        unreadable_nodes,
    })
    .into_response())
}
