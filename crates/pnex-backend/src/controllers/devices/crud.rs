use super::*;

/// Subscription tiers only apply to a SaaS deployment: a self-hosted
/// server has no quota, whatever tier its orgs carry (O37 — an install
/// switched from `saas` keeps its orgs' tiers).
pub(crate) fn tiers_enforced() -> bool {
    crate::services::retention::DeploymentMode::from_env()
        == crate::services::retention::DeploymentMode::Saas
}

/// Tier quota of the org for this device type (None = no cap).
pub(crate) async fn tier_limit_for(
    db: &DatabaseConnection,
    org: &OrgContext,
    type_name: &str,
) -> Result<Option<i32>> {
    if !tiers_enforced() {
        return Ok(None);
    }
    let Some(tier_id) = org.org.subscription_tier_id else {
        return Ok(None);
    };
    let Some(tier) = subscription_tiers::Entity::find_by_id(tier_id)
        .one(db)
        .await
        .map_err(|_| Error::InternalServerError)?
    else {
        return Ok(None);
    };
    Ok(match type_name.to_ascii_lowercase().as_str() {
        "sensor" => Some(tier.max_sensor_devices),
        "actuator" => Some(tier.max_actuator_devices),
        "mixed" => Some(tier.max_mixed_devices),
        _ => None,
    })
}

// ───────────────────── Device registry (org) ─────────────────────

#[derive(Debug, Default, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub(super) struct ListDevicesQuery {
    /// Type name; "all" = no-op.
    device_type: Option<String>,
    capability: Option<String>,
    /// Exact match on the firmware identifier.
    device_id: Option<String>,
    /// `true` | `false`; other or absent = all.
    #[param(value_type = Option<bool>)]
    active: Option<String>,
    /// Case-insensitive OR over device_id, model (name, pretty name,
    /// description), type and capabilities.
    search: Option<String>,
    /// D42: effective label (`name` or `name:value`, several comma-separated terms all required, inherited included).
    label: Option<String>,
    #[param(value_type = Option<i64>)]
    limit: Option<String>,
    #[param(value_type = Option<i64>)]
    offset: Option<String>,
}

/// `GET /api/v1/devices`: devices of the org, paginated (D14).
#[utoipa::path(
    get,
    path = "/api/v1/devices",
    tag = "devices",
    operation_id = "devices_list",
    summary = "List the devices of the organisation",
    description = "Paginated. `device_token` is only returned to writers.",
    params(ListDevicesQuery),
    responses(
        (status = 200, body = pnex_core::Paginated<pnex_core::Device>),
        (status = 400, description = "Invalid `label` filter (`field-invalid`)", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
pub(super) async fn list(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Query(q): Query<ListDevicesQuery>,
) -> Result<Response> {
    let page = pagination::PageParams::from(q.limit.as_deref(), q.offset.as_deref());
    // Filters, COUNT and LIMIT/OFFSET run in SQL (org-scoped); only the
    // page is hydrated (types, capabilities, tokens, states, builds, OTA).
    use sea_orm::sea_query::Query as SqlQuery;
    use sea_orm::{Condition, JoinType, RelationTrait};
    let mut select = device_registries::Entity::find()
        .filter(device_registries::Column::OrgId.eq(org.org.id))
        // Inner join: a registry row without its model is never listed.
        .join(
            JoinType::InnerJoin,
            device_registries::Relation::PredefinedDevices.def(),
        )
        .join(
            JoinType::LeftJoin,
            predefined_devices::Relation::DeviceTypes.def(),
        );
    if let Some(t) = q.device_type.as_deref().filter(|t| *t != "all") {
        select = select.filter(device_types::Column::Name.eq(t));
    }
    // Models carrying a capability that satisfies `cond`.
    let models_with_cap = |cond: sea_orm::sea_query::SimpleExpr| {
        SqlQuery::select()
            .column((
                predefined_device_capabilities::Entity,
                predefined_device_capabilities::Column::PredefinedDeviceId,
            ))
            .from(predefined_device_capabilities::Entity)
            .inner_join(
                device_capabilities::Entity,
                Expr::col((device_capabilities::Entity, device_capabilities::Column::Id)).equals((
                    predefined_device_capabilities::Entity,
                    predefined_device_capabilities::Column::DeviceCapabilityId,
                )),
            )
            .and_where(cond)
            .to_owned()
    };
    if let Some(c) = q.capability.as_deref() {
        select = select.filter(
            device_registries::Column::PredefinedDeviceId.in_subquery(models_with_cap(
                Expr::col((
                    device_capabilities::Entity,
                    device_capabilities::Column::Name,
                ))
                .eq(c),
            )),
        );
    }
    if let Some(v) = q.device_id.as_deref() {
        select = select.filter(device_registries::Column::DeviceId.eq(v));
    }
    match q.active.as_deref().map(str::to_ascii_lowercase).as_deref() {
        Some("true") => select = select.filter(device_registries::Column::Active.eq(true)),
        Some("false") => select = select.filter(device_registries::Column::Active.eq(false)),
        _ => {}
    }
    // Multi-field search: device_id, model (name/pretty/description), type,
    // capabilities — case-insensitive OR.
    if let Some(pat) = pagination::sql_search_pattern(q.search.as_deref()) {
        select =
            select.filter(
                Condition::any()
                    .add(pagination::sql_contains(
                        (
                            device_registries::Entity,
                            device_registries::Column::DeviceId,
                        ),
                        &pat,
                    ))
                    .add(pagination::sql_contains(
                        (predefined_devices::Entity, predefined_devices::Column::Name),
                        &pat,
                    ))
                    .add(pagination::sql_contains(
                        (
                            predefined_devices::Entity,
                            predefined_devices::Column::PrettyName,
                        ),
                        &pat,
                    ))
                    .add(pagination::sql_contains(
                        (
                            predefined_devices::Entity,
                            predefined_devices::Column::Description,
                        ),
                        &pat,
                    ))
                    .add(pagination::sql_contains(
                        (device_types::Entity, device_types::Column::Name),
                        &pat,
                    ))
                    .add(device_registries::Column::PredefinedDeviceId.in_subquery(
                        models_with_cap(pagination::sql_contains(
                            (
                                device_capabilities::Entity,
                                device_capabilities::Column::Name,
                            ),
                            &pat,
                        )),
                    )),
            );
    }
    // D42: effective label filter.
    match crate::services::resources::labels::list_filter(
        &ctx.db,
        org.org.id,
        q.label.as_deref(),
        pnex_core::resources::KIND_DEVICE,
    )
    .await
    {
        Ok(None) => {}
        Ok(Some(ids)) => {
            let ids: Vec<i64> = ids.iter().filter_map(|id| id.parse().ok()).collect();
            select = select.filter(device_registries::Column::Id.is_in(ids));
        }
        Err(crate::services::resources::labels::ListLabelFilterError::Invalid(reason)) => {
            return Ok(field_error("label", &reason));
        }
        Err(crate::services::resources::labels::ListLabelFilterError::Db(_)) => {
            return Err(Error::InternalServerError);
        }
    }
    // Newest first: a freshly registered device (wizard) shows up on
    // page 1.
    let select = select.order_by_desc(device_registries::Column::Id);
    let (count, rows) = pagination::sql_page(&ctx.db, select, page)
        .await
        .map_err(|_| Error::InternalServerError)?;

    // Page context, batched: models, types, capabilities, tokens, states.
    let pd_ids: Vec<i64> = rows.iter().map(|d| d.predefined_device_id).collect();
    let device_pks: Vec<i64> = rows.iter().map(|d| d.id).collect();
    let predefined: HashMap<i64, predefined_devices::Model> = if pd_ids.is_empty() {
        HashMap::new()
    } else {
        predefined_devices::Entity::find()
            .filter(predefined_devices::Column::Id.is_in(pd_ids.clone()))
            .all(&ctx.db)
            .await
            .map_err(|_| Error::InternalServerError)?
            .into_iter()
            .map(|p| (p.id, p))
            .collect()
    };
    let type_names: HashMap<i64, String> = device_types::Entity::find()
        .all(&ctx.db)
        .await
        .map_err(|_| Error::InternalServerError)?
        .into_iter()
        .map(|t| (t.id, t.name))
        .collect();
    let caps = capabilities_of(&ctx.db, &pd_ids).await?;
    // Device credentials only go to roles that provision devices (SEC-8):
    // a viewer gets no token / key.
    let tokens: HashMap<i64, device_tokens::Model> = if org.can("devices:write") {
        device_tokens::Entity::find()
            .filter(device_tokens::Column::DeviceRegistryId.is_in(device_pks.clone()))
            .all(&ctx.db)
            .await
            .map_err(|_| Error::InternalServerError)?
            .into_iter()
            .map(|t| (t.device_registry_id, t))
            .collect()
    } else {
        HashMap::new()
    };
    // Liveness leases (D108): last seen + connected per device, batched.
    let states = crate::services::device_liveness::seen_many(&ctx.db, &device_pks).await?;

    // Latest build per device of the page (batched, keyed by the registry
    // device_id string like build_records); `order_by_desc(Id)`: the newest
    // record wins in the map.
    let mut page_devices: Vec<pnex_core::Device> = Vec::with_capacity(rows.len());
    for device in rows {
        let Some(predefined) = predefined.get(&device.predefined_device_id) else {
            continue;
        };
        let type_name = type_names
            .get(&predefined.device_type_id)
            .map(String::as_str)
            .unwrap_or_default();
        let token = tokens.get(&device.id);
        let (last_seen, connected) = states.get(&device.id).map_or((None, false), |st| {
            (st.last_seen.map(|t| t.to_rfc3339()), st.connected)
        });
        page_devices.push(device_dto(
            device,
            predefined,
            type_name,
            caps.get(&predefined.id).map(Vec::as_slice).unwrap_or(&[]),
            token,
            last_seen,
            connected,
            None,
            None, // ota hydrated in batch below
        ));
    }
    let page_device_ids: Vec<String> = page_devices.iter().map(|d| d.device_id.clone()).collect();
    if !page_device_ids.is_empty() {
        let mut builds: HashMap<String, pnex_core::LatestBuild> = latest_builds_by_device(
            build_records::Entity::find()
                .filter(build_records::Column::OrgId.eq(org.org.id))
                .filter(build_records::Column::DeviceId.is_in(page_device_ids))
                .order_by_desc(build_records::Column::Id)
                .all(&ctx.db)
                .await
                .map_err(|_| Error::InternalServerError)?,
        );
        for device in &mut page_devices {
            device.latest_build = builds.remove(&device.device_id);
        }
    }

    // Active OTA deployments for the page devices (batch — newest wins).
    let page_device_pks: Vec<i64> = page_devices.iter().map(|d| d.id).collect();
    if !page_device_pks.is_empty() {
        let mut ota_by_device: HashMap<i64, pnex_core::OtaAssignmentState> = HashMap::new();
        for row in ota_assignments::Entity::find()
            .filter(ota_assignments::Column::DeviceRegistryId.is_in(page_device_pks))
            .filter(ota_assignments::Column::State.is_in([
                crate::services::ota::ST_PENDING,
                crate::services::ota::ST_DOWNLOADING,
                crate::services::ota::ST_FLASHING,
            ]))
            .order_by_desc(ota_assignments::Column::Id)
            .all(&ctx.db)
            .await
            .map_err(|_| Error::InternalServerError)?
        {
            ota_by_device
                .entry(row.device_registry_id)
                .or_insert_with(|| ota_state_dto(row));
        }
        for device in &mut page_devices {
            device.ota = ota_by_device.remove(&device.id);
        }
    }
    let mut filters = Vec::new();
    if let Some(t) = q.device_type.as_ref().filter(|t| t.as_str() != "all") {
        filters.push(("device_type".to_string(), t.clone()));
    }
    if let Some(c) = &q.capability {
        filters.push(("capability".to_string(), c.clone()));
    }
    if let Some(v) = &q.device_id {
        filters.push(("device_id".to_string(), v.clone()));
    }
    if let Some(v) = &q.active {
        filters.push(("active".to_string(), v.clone()));
    }
    if let Some(v) = &q.search {
        filters.push(("search".to_string(), v.clone()));
    }
    if let Some(v) = q.label.as_ref().filter(|v| !v.is_empty()) {
        filters.push(("label".to_string(), v.clone()));
    }
    format::json(pagination::envelope(
        "/api/v1/devices",
        &filters,
        page,
        count,
        page_devices,
    ))
}

/// `POST /api/v1/devices`: inactive creation + token, or reactivation.
#[utoipa::path(
    post,
    path = "/api/v1/devices",
    tag = "devices",
    operation_id = "devices_create",
    summary = "Register a device, or reactivate a known inactive one",
    request_body = pnex_core::CreateDevice,
    responses(
        (status = 201, description = "Created (inactive, with its token)", body = pnex_core::Device),
        (status = 200, description = "Known inactive device reactivated", body = pnex_core::DeviceReactivated),
        (status = 400, description = "`field-invalid` (`errors.fields`), `device-board-unknown`, `device-board-soc-mismatch`, `firmware-family-locked`, `firmware-chip-mismatch`, `device-already-active` or `device-quota-reached`", body = crate::openapi::ErrorDetail),
        (status = 403, description = "Viewer role or tier quota reached", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
pub(super) async fn create(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Json(params): Json<pnex_core::CreateDevice>,
) -> Result<Response> {
    let device_id = params.device_id.trim().to_string();
    if device_id.is_empty() {
        return Ok(field_error("device_id", err_codes::FIELD_REQUIRED));
    }

    let Some(predefined) = predefined_devices::Entity::find()
        .filter(predefined_devices::Column::Name.eq(&params.predefined_device_name))
        .one(&ctx.db)
        .await
        .map_err(|_| Error::InternalServerError)?
    else {
        return Ok(field_error(
            "predefined_device_name",
            err_codes::FIELD_NOT_FOUND,
        ));
    };

    // A browser agent comes from pairing (it holds no device token).
    if predefined.name == pnex_core::BROWSER_AGENT_PREDEF {
        return Err(crate::controllers::coded_error(
            StatusCode::BAD_REQUEST,
            err_codes::EXTENSION_AGENT_PAIR_ONLY,
            "A browser agent is paired from the extension.",
            None,
        ));
    }

    // Board variant validated then frozen at registration: the device keeps
    // ITS variant even when the model evolves. Absent = the model's default
    // board.
    let frozen_board_id = match params.board_id {
        Some(bid) => {
            let board_found = mcu_boards::Entity::find_by_id(bid)
                .one(&ctx.db)
                .await
                .map_err(|_| Error::InternalServerError)?;
            let Some(board) = board_found else {
                return Err(crate::controllers::coded_error(
                    StatusCode::BAD_REQUEST,
                    err_codes::DEVICE_BOARD_UNKNOWN,
                    "Unknown board.",
                    None,
                ));
            };
            let default_found = mcu_boards::Entity::find_by_id(predefined.board_id)
                .one(&ctx.db)
                .await
                .map_err(|_| Error::InternalServerError)?;
            // A model without its default board is a catalogue defect.
            let Some(default_board) = default_found else {
                return Err(Error::InternalServerError);
            };
            // Compatible = same SoC known to the chip-caps, or else the same
            // raw value (boards with an unknown SoC).
            let compatible = match (
                pnex_core::Soc::from_board_soc(&board.soc),
                pnex_core::Soc::from_board_soc(&default_board.soc),
            ) {
                (Some(a), Some(b)) => a == b,
                _ => board.soc == default_board.soc,
            };
            if !compatible {
                return Err(crate::controllers::coded_error(
                    StatusCode::BAD_REQUEST,
                    err_codes::DEVICE_BOARD_SOC_MISMATCH,
                    "The board does not carry the device's chip.",
                    None,
                ));
            }
            Some(bid)
        }
        None => Some(predefined.board_id),
    };

    // Custom firmware chosen at provisioning (D94): project of the org whose
    // chip family matches the frozen board SoC.
    if let Some(pid) = params.firmware_project_id {
        // Predefined boards and agents keep their firmware (edge.md §2.2).
        if !pnex_core::DeviceFamily::of(&predefined.name).accepts_custom_firmware() {
            return Err(Error::CustomError(
                StatusCode::BAD_REQUEST,
                loco_rs::controller::ErrorDetail::new(
                    err_codes::FIRMWARE_FAMILY_LOCKED,
                    "This model runs a firmware maintained by PneX: only generic models accept a custom firmware.",
                ),
            ));
        }
        let project = crate::models::_entities::firmware_projects::Entity::find_by_id(pid)
            .filter(crate::models::_entities::firmware_projects::Column::OrgId.eq(org.org.id))
            .one(&ctx.db)
            .await
            .map_err(|_| Error::InternalServerError)?;
        let Some(project) = project else {
            return Ok(field_error(
                "firmware_project_id",
                err_codes::FIELD_NOT_FOUND,
            ));
        };
        let board_soc = match frozen_board_id {
            Some(bid) => mcu_boards::Entity::find_by_id(bid)
                .one(&ctx.db)
                .await
                .map_err(|_| Error::InternalServerError)?
                .and_then(|b| pnex_core::Soc::from_board_soc(&b.soc)),
            None => None,
        };
        if board_soc.map(|s| s.name()) != Some(project.chip_family.as_str()) {
            return Err(Error::CustomError(
                StatusCode::BAD_REQUEST,
                loco_rs::controller::ErrorDetail::new(
                    err_codes::FIRMWARE_CHIP_MISMATCH,
                    "The device chip does not match the project chip family.",
                ),
            ));
        }
    }

    // Device known to the org: reactivation (200) or refusal (400).
    if let Some(existing) = device_registries::Entity::find()
        .filter(
            device_registries::Column::OrgId
                .eq(org.org.id)
                .and(device_registries::Column::DeviceId.eq(&device_id)),
        )
        .one(&ctx.db)
        .await
        .map_err(|_| Error::InternalServerError)?
    {
        if existing.active {
            return Err(crate::controllers::coded_error(
                StatusCode::BAD_REQUEST,
                pnex_core::err_codes::DEVICE_ALREADY_ACTIVE,
                "This device is already registered and active.",
                None,
            ));
        }
        let txn = ctx
            .db
            .begin()
            .await
            .map_err(|_| Error::InternalServerError)?;
        let mut active: device_registries::ActiveModel = existing.into();
        active.active = Set(true);
        let device = active
            .update(&txn)
            .await
            .map_err(|_| Error::InternalServerError)?;
        ensure_token(&txn, &device).await?;
        txn.commit().await.map_err(|_| Error::InternalServerError)?;
        return Ok((
            StatusCode::OK,
            format::json(pnex_core::DeviceReactivated { reactivated: true }),
        )
            .into_response());
    }

    // Tier quota: all states combined.
    let type_name = device_types::Entity::find_by_id(predefined.device_type_id)
        .one(&ctx.db)
        .await
        .map_err(|_| Error::InternalServerError)?
        .map(|t| t.name)
        .unwrap_or_default();
    let tier_limit = tier_limit_for(&ctx.db, &org, &type_name).await?;

    // Inactive creation + token (one transaction: never a device without its
    // token).
    let is_agent = predefined.name == pnex_core::EDGE_AGENT_PREDEF;
    // Only agents ingest free-form keys; boards announce their metrics.
    let allow_dynamic = is_agent;
    // Edge agent (D95): free-form keys, bounded by a larger distinct keys
    // quota (editable from the UI).
    let max_unique = if is_agent {
        crate::services::edge_agent::AGENT_DEFAULT_MAX_KEYS
    } else {
        100
    };
    let txn = ctx
        .db
        .begin()
        .await
        .map_err(|_| Error::InternalServerError)?;
    if let Some(limit) = tier_limit {
        // Count + insert atomic per org across pods: the advisory lock is
        // held by this transaction until the device row is committed, so
        // two concurrent creations can never both see `limit - 1`.
        crate::services::db_lock::xact_lock(
            &txn,
            crate::services::db_lock::ns::DEVICE_QUOTA,
            org.org.id,
        )
        .await
        .map_err(|_| Error::InternalServerError)?;
        let count = device_registries::Entity::find()
            .filter(device_registries::Column::OrgId.eq(org.org.id))
            .inner_join(predefined_devices::Entity)
            .filter(predefined_devices::Column::DeviceTypeId.eq(predefined.device_type_id))
            .count(&txn)
            .await
            .map_err(|_| Error::InternalServerError)? as i64;
        if count >= i64::from(limit) {
            return Err(crate::controllers::coded_error(
                StatusCode::BAD_REQUEST,
                pnex_core::err_codes::DEVICE_QUOTA_REACHED,
                format!(
                    "Device limit reached for {} devices in your subscription tier.",
                    type_name.to_ascii_lowercase()
                ),
                Some(serde_json::json!({ "type": type_name.to_ascii_lowercase() })),
            ));
        }
    }

    // Soldered screen (builtin board profile): seed the peripherals jsonb
    // at creation — pins reserved from day one, UI shows the locked state.
    let builtin_screen_kind: Option<String> = match frozen_board_id {
        Some(bid) => mcu_boards::Entity::find_by_id(bid)
            .one(&txn)
            .await
            .map_err(|_| Error::InternalServerError)?
            .and_then(|b| b.details)
            .and_then(|d| serde_json::from_value::<pnex_core::BoardDetails>(d).ok())
            .and_then(|p| {
                p.peripherals
                    .screens
                    .iter()
                    .find(|s| s.builtin)
                    .map(|s| s.kind.clone())
            }),
        None => None,
    };

    let device = device_registries::ActiveModel {
        device_id: Set(device_id),
        active: Set(false),
        allow_dynamic_measurements: Set(allow_dynamic),
        discovered_measurements: Set(None),
        max_unique_measurements: Set(max_unique),
        org_id: Set(org.org.id),
        predefined_device_id: Set(predefined.id),
        board_id: Set(frozen_board_id),
        firmware_project_id: Set(params.firmware_project_id),
        // No screen seeded for a custom firmware: it owns every pin.
        peripherals: Set(builtin_screen_kind
            .filter(|_| params.firmware_project_id.is_none())
            .map(|k| serde_json::json!({ "screen": k }))),
        ..Default::default()
    }
    .insert(&txn)
    .await
    .map_err(|_| Error::InternalServerError)?;
    ensure_token(&txn, &device).await?;
    txn.commit().await.map_err(|_| Error::InternalServerError)?;

    let dto = device_full(&ctx.db, device).await?;
    Ok((StatusCode::CREATED, format::json(dto)).into_response())
}

/// `GET /api/v1/devices/{id}`: detail, any org member.
#[utoipa::path(
    get,
    path = "/api/v1/devices/{id}",
    tag = "devices",
    operation_id = "devices_get",
    summary = "Get a device",
    description = "One device of the org: its model, its capabilities, whether it is active and connected, when it was last seen, its firmware version, its last build and its update in progress. `id` is the number the list gives, not the `device_id` slug. Its token comes only with `devices:write`. Requires `devices:read`.",
    params(("id" = i64, Path, description = "Device registry id")),
    responses(
        (status = 200, body = pnex_core::Device),
        (status = 404, body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
pub(super) async fn detail(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<i64>,
) -> Result<Response> {
    let Some(device) = find_device(&ctx.db, &org, id).await? else {
        return Err(Error::NotFound);
    };
    let mut dto = device_full(&ctx.db, device).await?;
    // Same credential rule as the list (SEC-8).
    if !org.can("devices:write") {
        dto.device_token = None;
    }
    format::json(dto)
}

/// `DELETE /api/v1/devices/{id}`: device + token + build_records.
/// 204 without a body (the cleaned-records count goes to the logs).
#[utoipa::path(
    delete,
    path = "/api/v1/devices/{id}",
    tag = "devices",
    operation_id = "devices_delete",
    summary = "Delete a device, its token and its build records",
    params(("id" = i64, Path, description = "Device registry id")),
    responses(
        (status = 204, description = "Deleted"),
        (status = 403, body = crate::openapi::ErrorDetail),
        (status = 404, body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
pub(super) async fn delete(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<i64>,
) -> Result<Response> {
    let Some(device) = find_device(&ctx.db, &org, id).await? else {
        return Err(Error::NotFound);
    };
    // A browser agent holds its owner's session: theirs or an admin's to cut.
    let allowed = crate::services::extension::may_disconnect(
        &ctx.db,
        org.org.id,
        device.id,
        org.auth.user.id,
        org.can("extension:share"),
    )
    .await
    .map_err(|_| Error::InternalServerError)?;
    if !allowed {
        return Err(crate::auth::access_denied("extension:share"));
    }
    let cleaned = build_records::Entity::delete_many()
        .filter(
            build_records::Column::OrgId
                .eq(org.org.id)
                .and(build_records::Column::DeviceId.eq(&device.device_id)),
        )
        .exec(&ctx.db)
        .await
        .map_err(|_| Error::InternalServerError)?
        .rows_affected;
    device_tokens::Entity::delete_many()
        .filter(device_tokens::Column::DeviceRegistryId.eq(device.id))
        .exec(&ctx.db)
        .await
        .map_err(|_| Error::InternalServerError)?;
    // D42: symmetric purge of the organization layer (labels, tree,
    // edges at both ends) — no effect on the firmware or the contract.
    crate::services::resources::purge_for(
        &ctx.db,
        org.org.id,
        pnex_core::resources::KIND_DEVICE,
        &device.id.to_string(),
    )
    .await
    .map_err(|_| Error::InternalServerError)?;
    device_registries::Entity::delete_by_id(device.id)
        .exec(&ctx.db)
        .await
        .map_err(|_| Error::InternalServerError)?;
    tracing::info!(device = %device.device_id, firmware_cleaned = cleaned, "device deleted");
    Ok(StatusCode::NO_CONTENT.into_response())
}
