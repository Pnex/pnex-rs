//! The platform's system mail on the System page (proposals.md D1063). Platform
//! admins only: it sends on behalf of every org.

use axum::extract::State;
use axum::routing::{get, post};
use axum::Json;
use loco_rs::controller::format;
use loco_rs::prelude::*;
use pnex_core::{SystemMail, SystemMailInput};

use crate::auth::PlatformAdmin;
use crate::controllers::notify::channels::validate_channel_input;
use crate::controllers::secrets::{keyring, store_error};
use crate::services::secrets::{self, store::Writer};
use crate::services::system_mail::{self, CONSUMER, KIND, NAME};

pub fn routes() -> Routes {
    Routes::new()
        .prefix("/api/v1/system")
        .add("/mail", get(read).put(save))
        .add("/mail/test", post(test))
}

#[utoipa::path(
    get,
    path = "/api/v1/system/mail",
    tag = "system",
    operation_id = "system_mail_get",
    summary = "Read the system mail",
    description = "Platform admin only. The SMTP channel PneX sends its own e-mails through (notices of proposals, by default for every org): its config with secrets masked, and whether it sends.",
    responses(
        (status = 200, body = SystemMail),
        (status = 403, description = "`platform-admin-required`: not a platform admin", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = []))
)]
async fn read(_admin: PlatformAdmin, State(ctx): State<AppContext>) -> Result<Response> {
    match system_mail::view(&ctx.db).await {
        Ok(v) => format::json(v),
        Err(e) => store_error(e),
    }
}

#[utoipa::path(
    put,
    path = "/api/v1/system/mail",
    tag = "system",
    operation_id = "system_mail_set",
    summary = "Set the system mail",
    description = "Platform admin only. Saves the SMTP channel of the system mail. A typed secret is stored in the platform's vault; an absent or `null` secret keeps its value.",
    request_body = SystemMailInput,
    responses(
        (status = 200, body = SystemMail),
        (status = 400, description = "`notify-channel-config-invalid` (`args.detail`), `notify-channel-field-required` (`args.field`) or a vault error", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`platform-admin-required`: not a platform admin", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = []))
)]
async fn save(
    admin: PlatformAdmin,
    State(ctx): State<AppContext>,
    Json(body): Json<SystemMailInput>,
) -> Result<Response> {
    let previous = system_mail::stored(&ctx.db)
        .await
        .map_err(super::db_error)?
        .map(|(c, _)| c);
    let mut merged = match &previous {
        Some(old) => pnex_notify::merge_config(KIND, old, &body.config),
        None => body.config.clone(),
    };
    // Each send names its recipient: no stored `to`.
    if let Some(c) = merged.as_object_mut() {
        c.remove("to");
    }
    let ring = match keyring(&ctx) {
        Ok(r) => r,
        Err(e) => return store_error(e),
    };
    let plan = match secrets::notify::plan(&ctx.db, &ring, None, KIND, &merged, None).await {
        Ok(p) => p,
        Err(e) => return store_error(e),
    };
    // The channel requires recipients: checked with the sender standing in.
    let mut check = plan.sendable.clone();
    if let (Some(c), Some(from)) = (check.as_object_mut(), merged.get("from").cloned()) {
        c.insert("to".into(), from);
    }
    if let Some(resp) = validate_channel_input(KIND, NAME, &check) {
        return Ok(resp);
    }
    let txn = ctx.db.begin().await.map_err(super::db_error)?;
    let writer = Writer {
        org_id: None,
        user_id: Some(admin.0.user.id),
    };
    let previous = previous.as_ref().map(|c| (KIND, NAME, c));
    let config =
        match secrets::notify::commit(&txn, &ring, writer, true, CONSUMER, NAME, previous, plan)
            .await
        {
            Ok(c) => c,
            Err(e) => return store_error(e),
        };
    system_mail::put(&txn, &config, body.enabled, admin.0.user.id)
        .await
        .map_err(super::db_error)?;
    txn.commit().await.map_err(super::db_error)?;
    read(admin, State(ctx)).await
}

#[utoipa::path(
    post,
    path = "/api/v1/system/mail/test",
    tag = "system",
    operation_id = "system_mail_test",
    summary = "Send a test of the system mail",
    description = "Platform admin only. Sends a test e-mail through the saved system mail to the caller's own account address.",
    responses(
        (status = 204, description = "Sent"),
        (status = 403, description = "`platform-admin-required`: not a platform admin", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`system-mail-unset`: not configured or turned off, or the caller has no e-mail", body = crate::openapi::ErrorDetail),
        (status = 502, description = "`notify-test-failed` (`args.detail`)", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = []))
)]
async fn test(admin: PlatformAdmin, State(ctx): State<AppContext>) -> Result<Response> {
    let unset = || {
        super::coded_error(
            axum::http::StatusCode::CONFLICT,
            pnex_core::err_codes::SYSTEM_MAIL_UNSET,
            "The system mail is not configured, is turned off, or you have no e-mail address.",
            None,
        )
    };
    let to = admin.0.user.email.trim().to_string();
    if to.is_empty() {
        return Err(unset());
    }
    let ring = match keyring(&ctx) {
        Ok(r) => r,
        Err(e) => return store_error(e),
    };
    let msg = pnex_notify::Message {
        subject: Some("PneX system mail test".into()),
        body: "This test confirms that PneX can send its own e-mails.".into(),
        meta: serde_json::Value::Null,
    };
    match system_mail::send(&ctx.db, &ring, &to, &msg).await {
        Ok(true) => Ok(axum::http::StatusCode::NO_CONTENT.into_response()),
        Ok(false) => Err(unset()),
        Err(detail) => Err(super::coded_error(
            axum::http::StatusCode::BAD_GATEWAY,
            pnex_core::err_codes::NOTIFY_TEST_FAILED,
            format!("Test send failed: {detail}"),
            Some(serde_json::json!({ "detail": detail })),
        )),
    }
}

pub fn openapi() -> utoipa::openapi::OpenApi {
    #[derive(utoipa::OpenApi)]
    #[openapi(
        paths(read, save, test),
        components(schemas(SystemMail, SystemMailInput))
    )]
    struct Doc;
    <Doc as utoipa::OpenApi>::openapi()
}
