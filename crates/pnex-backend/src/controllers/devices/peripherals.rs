use super::*;

/// `PUT /api/v1/devices/{id}/peripherals`: builtin peripherals picked by
/// the user (active screen = pins reserved server-side + firmware define at
/// the next build). Allowed when the device can carry a screen: v2 profile
/// of its board (`screens[]`) **or** the model declaration
/// (`predefined_devices.peripherals.screen`).
#[utoipa::path(
    put,
    path = "/api/v1/devices/{id}/peripherals",
    tag = "devices",
    operation_id = "devices_update_peripherals",
    summary = "Pick the screen of the device",
    description = "Chooses which screen the device has, among those its board or its model declares, or none. The pins of the screen become reserved. Nothing is sent to the device: the choice applies at the next firmware build. A soldered screen cannot be removed. Requires `devices:write`.",
    params(("id" = i64, Path, description = "Device registry id"), crate::services::item_revision::Expected),
    request_body = pnex_core::UpdateDevicePeripherals,
    responses(
        (status = 200, body = pnex_core::DevicePeripheralsUpdated),
        (status = 400, body = crate::openapi::ErrorDetail),
        (status = 403, body = crate::openapi::ErrorDetail),
        (status = 404, body = crate::openapi::ErrorDetail),
        (status = 409, description = "`item-version-conflict`: changed since it was read", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
pub(super) async fn update_peripherals(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(id): Path<i64>,
    Query(expected): Query<crate::services::item_revision::Expected>,
    Json(body): Json<pnex_core::UpdateDevicePeripherals>,
) -> Result<Response> {
    let held = expected.hold(&ctx.db, &format!("device:{id}")).await?;
    let Some(device) = find_device(&ctx.db, &org, id).await? else {
        return Err(Error::NotFound);
    };
    held.check(&dto::device_revision(&device))?;
    // Sources of the screen capability: v2 profile of the frozen board, or the
    // predefined model itself (black boxes with a screen).
    let profile_screens = crate::services::provisioning::load_board_details(&ctx.db, &device)
        .await?
        .map(|p| p.peripherals.screens)
        .unwrap_or_default();
    let predefined = predefined_devices::Entity::find_by_id(device.predefined_device_id)
        .one(&ctx.db)
        .await
        .map_err(|_| Error::InternalServerError)?;
    let model_screen_kind = predefined.as_ref().and_then(screen_capability);

    // Soldered (builtin) screen: disabling it is refused — it is wired on
    // the board, the pins stay reserved for good.
    if body.screen == ScreenChoice::None {
        if let Some(builtin) = profile_screens.iter().find(|s| s.builtin) {
            return Err(crate::controllers::coded_error(
                StatusCode::BAD_REQUEST,
                pnex_core::err_codes::DEVICE_SCREEN_BUILTIN_LOCKED,
                format!(
                    "Soldered builtin screen — it cannot be disabled ({}).",
                    builtin.name
                ),
                Some(serde_json::json!({ "name": builtin.name })),
            ));
        }
    }

    // Resolve the request against the declared capacity (board profile
    // first, model declaration as fallback) into a concrete driver kind.
    let kind: Option<String> = if !profile_screens.is_empty() {
        match &body.screen {
            ScreenChoice::None => None,
            ScreenChoice::Kind(k) => match profile_screens.iter().find(|s| s.kind == *k) {
                Some(_) => Some(k.clone()),
                None => {
                    let declared: Vec<&str> =
                        profile_screens.iter().map(|s| s.kind.as_str()).collect();
                    return Err(crate::controllers::coded_error(
                        StatusCode::BAD_REQUEST,
                        pnex_core::err_codes::DEVICE_SCREEN_NOT_DECLARED,
                        format!(
                            "Screen \"{k}\" is not declared on the device board (declared screens: {}).",
                            declared.join(", ")
                        ),
                        Some(serde_json::json!({ "kind": k, "declared": declared.join(", ") })),
                    ));
                }
            },
        }
    } else if let Some(model_kind) = model_screen_kind {
        let requested = match &body.screen {
            ScreenChoice::None => None,
            ScreenChoice::Kind(k) => Some(k.clone()),
        };
        match requested {
            // The model's screen; kind must match exactly.
            Some(k) if k == model_kind => Some(model_kind),
            Some(k) => {
                return Err(crate::controllers::coded_error(
                    StatusCode::BAD_REQUEST,
                    pnex_core::err_codes::DEVICE_SCREEN_NOT_DECLARED,
                    format!(
                        "Screen \"{k}\" is not declared by the device model (declared screen: {model_kind})."
                    ),
                    Some(serde_json::json!({ "kind": k, "declared": model_kind })),
                ));
            }
            None => None,
        }
    } else if !matches!(body.screen, ScreenChoice::None) {
        return Err(crate::controllers::coded_error(
            StatusCode::BAD_REQUEST,
            pnex_core::err_codes::DEVICE_SCREEN_NONE_DECLARED,
            "This device cannot carry a screen (none declared on its board profile nor its model).",
            None,
        ));
    } else {
        None
    };

    // Wire value: never persist the legacy `true` — the concrete kind (or
    // null) so the build resolution stays unambiguous.
    let wire = kind.clone().map(serde_json::Value::from);
    let mut am: device_registries::ActiveModel = device.into();
    am.peripherals = Set(Some(serde_json::json!({ "screen": wire })));
    let device = am
        .update(&ctx.db)
        .await
        .map_err(|_| Error::InternalServerError)?;
    format::json(pnex_core::DevicePeripheralsUpdated {
        revision: dto::device_revision(&device),
        screen: kind.clone(),
        screen_kind: kind,
        // The firmware define only takes effect at the next build.
        rebuild_required: true,
    })
}

/// Screen capability of the model (`predefined_devices.peripherals` jsonb, e.g.
/// `{"screen": {"kind": "ssd1306"}}`) → driver kind.
pub(super) fn screen_capability(pd: &predefined_devices::Model) -> Option<String> {
    pd.peripherals
        .as_ref()
        .and_then(|p| p.get("screen"))
        .and_then(|s| s.get("kind"))
        .and_then(|k| k.as_str())
        .map(str::to_string)
}
