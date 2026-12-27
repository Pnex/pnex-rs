use super::*;

// ──────────────────── Notices sent outside the app (D1063) ────────────────────

use crate::services::notice_sends;
use pnex_core::notice::{NoticeSettings, NoticeTemplate, NoticeTemplateInput};
use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};

fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(DatabaseBackend::Postgres, sql, values)
}

/// `GET /api/v1/notify/notice-settings`.
#[utoipa::path(
    get,
    path = "/api/v1/notify/notice-settings",
    tag = "notify",
    operation_id = "notify_notice_settings_get",
    summary = "Read where the org e-mails personal notices",
    description = "The `smtp` channel of the org that sends the e-mail of personal notices (proposals awaiting a decision), or `null` for the platform's system mail.",
    responses((status = 200, body = NoticeSettings)),
    security(("bearer" = [], "org" = []))
)]
pub(super) async fn notice_settings(
    State(ctx): State<AppContext>,
    org: OrgContext,
) -> Result<Response> {
    let row = ctx
        .db
        .query_one_raw(stmt(
            "SELECT notice_channel_id FROM organizations WHERE id = $1",
            vec![org.org.id.into()],
        ))
        .await
        .map_err(|_| Error::InternalServerError)?;
    let channel_id = row
        .and_then(|r| r.try_get::<Option<Uuid>>("", "notice_channel_id").ok())
        .flatten();
    format::json(NoticeSettings { channel_id })
}

/// `PUT /api/v1/notify/notice-settings`.
#[utoipa::path(
    put,
    path = "/api/v1/notify/notice-settings",
    tag = "notify",
    operation_id = "notify_notice_settings_set",
    summary = "Choose where the org e-mails personal notices",
    description = "Sets the `smtp` channel of the org that sends the e-mail of personal notices; `null` returns to the platform's system mail. Owner or admin.",
    request_body = NoticeSettings,
    responses(
        (status = 200, body = NoticeSettings),
        (status = 400, description = "`field-invalid` on `channel_id`: not an `smtp` channel of the org", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
pub(super) async fn set_notice_settings(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Json(body): Json<NoticeSettings>,
) -> Result<Response> {
    if let Some(id) = body.channel_id {
        let found = ctx
            .db
            .query_one_raw(stmt(
                "SELECT 1 FROM notify_channels WHERE org_id = $1 AND id = $2 AND kind = 'smtp'",
                vec![org.org.id.into(), id.into()],
            ))
            .await
            .map_err(|_| Error::InternalServerError)?;
        if found.is_none() {
            return Ok(crate::controllers::field_error(
                "channel_id",
                pnex_core::err_codes::FIELD_INVALID,
            ));
        }
    }
    ctx.db
        .execute_raw(stmt(
            "UPDATE organizations SET notice_channel_id = $2 WHERE id = $1",
            vec![org.org.id.into(), body.channel_id.into()],
        ))
        .await
        .map_err(|_| Error::InternalServerError)?;
    format::json(body)
}

#[derive(Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub(super) struct LangQuery {
    /// Language of the defaults: `en` (default) or `fr`.
    #[serde(default)]
    lang: Option<String>,
}

/// The default text of a notice has one revision, whatever its language.
fn notice_revision(own: Option<&notify_templates::Model>) -> String {
    crate::services::item_revision::of(&own.map(|t| (&t.subject, &t.body)))
}

/// `GET /api/v1/notify/notice-templates`.
#[utoipa::path(
    get,
    path = "/api/v1/notify/notice-templates",
    tag = "notify",
    operation_id = "notify_notice_templates_list",
    summary = "List the texts of notices sent outside the app",
    description = "One text per notice kind: the org's own when it edited it, else the default in `lang`. Variables: `title`, `due`, `link`, `org`; for `process_late` also `count` and `state`.",
    params(LangQuery),
    responses((status = 200, body = pnex_core::Paginated<NoticeTemplate>)),
    security(("bearer" = [], "org" = []))
)]
pub(super) async fn notice_templates(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Query(q): Query<LangQuery>,
) -> Result<Response> {
    let lang = q.lang.unwrap_or_else(|| "en".into());
    let rows = notify_templates::Entity::find()
        .filter(notify_templates::Column::OrgId.eq(org.org.id))
        .filter(notify_templates::Column::Purpose.is_not_null())
        .all(&ctx.db)
        .await
        .map_err(|_| Error::InternalServerError)?;
    let results: Vec<NoticeTemplate> = notice_sends::purposes()
        .into_iter()
        .filter_map(|purpose| {
            if let Some(t) = rows.iter().find(|t| t.purpose.as_deref() == Some(&purpose)) {
                return Some(NoticeTemplate {
                    revision: notice_revision(Some(t)),
                    purpose,
                    subject: t.subject.clone(),
                    body: t.body.clone(),
                    overridden: true,
                });
            }
            let (subject, body) = notice_sends::default_template(&purpose, &lang)?;
            Some(NoticeTemplate {
                revision: notice_revision(None),
                purpose,
                subject: Some(subject),
                body,
                overridden: false,
            })
        })
        .collect();
    let page = pagination::PageParams::from(None, None);
    let count = results.len() as i64;
    Ok(format::json(pagination::envelope(
        "/api/v1/notify/notice-templates",
        &[],
        page,
        count,
        results,
    ))
    .into_response())
}

fn known_purpose(purpose: &str) -> Option<Response> {
    if notice_sends::purposes().iter().any(|p| p == purpose) {
        None
    } else {
        Some(crate::controllers::field_error(
            "purpose",
            pnex_core::err_codes::FIELD_INVALID,
        ))
    }
}

/// `PUT /api/v1/notify/notice-templates/{purpose}`.
#[utoipa::path(
    put,
    path = "/api/v1/notify/notice-templates/{purpose}",
    tag = "notify",
    operation_id = "notify_notice_templates_set",
    summary = "Edit the text of a notice kind",
    description = "Saves the org's own text for a notice kind, used in every language instead of the default. Variables: `title`, `due`, `link`, `org`; for `process_late` also `count` and `state`.",
    params(("purpose" = String, Path, description = "Notice kind, e.g. `proposal_request`"), crate::services::item_revision::Expected),
    request_body = NoticeTemplateInput,
    responses(
        (status = 200, body = NoticeTemplate),
        (status = 400, description = "`field-invalid` (unknown `purpose`), `required` `body`, or `notify-template-render` (`args.detail`)", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`item-version-conflict`: changed since it was read", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
pub(super) async fn set_notice_template(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(purpose): Path<String>,
    Query(expected): Query<crate::services::item_revision::Expected>,
    Json(body): Json<NoticeTemplateInput>,
) -> Result<Response> {
    let held = expected
        .hold(&ctx.db, &format!("notice:{}:{purpose}", org.org.id))
        .await?;
    let own = notify_templates::Entity::find()
        .filter(notify_templates::Column::OrgId.eq(org.org.id))
        .filter(notify_templates::Column::Purpose.eq(&purpose))
        .one(&ctx.db)
        .await
        .map_err(crate::controllers::db_error)?;
    held.check(&notice_revision(own.as_ref()))?;
    if let Some(resp) = known_purpose(&purpose) {
        return Ok(resp);
    }
    if body.body.trim().is_empty() {
        return Ok(crate::controllers::field_error(
            "body",
            pnex_core::err_codes::FIELD_REQUIRED,
        ));
    }
    let subject = body
        .subject
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let sample = serde_json::json!({
        "title": "T", "due": "2026-01-01 00:00 UTC", "link": "/proposals", "org": "O",
        "count": 2, "state": "S"
    });
    if let Err(e) = pnex_notify::render(
        subject.as_deref(),
        &body.body,
        &Default::default(),
        sample,
        serde_json::Value::Null,
    ) {
        return Err(template_render_error(&e));
    }
    ctx.db
        .execute_raw(stmt(
            "INSERT INTO notify_templates (org_id, name, subject, body, purpose) \
             VALUES ($1, $2, $3, $4, $5) \
             ON CONFLICT (org_id, purpose) WHERE purpose IS NOT NULL \
             DO UPDATE SET subject = $3, body = $4, updated_at = now()",
            vec![
                org.org.id.into(),
                format!("notice/{purpose}").into(),
                subject.clone().into(),
                body.body.clone().into(),
                purpose.clone().into(),
            ],
        ))
        .await
        .map_err(|_| Error::InternalServerError)?;
    format::json(NoticeTemplate {
        revision: crate::services::item_revision::of(&Some((&subject, &body.body))),
        purpose,
        subject,
        body: body.body,
        overridden: true,
    })
}

/// `DELETE /api/v1/notify/notice-templates/{purpose}`.
#[utoipa::path(
    delete,
    path = "/api/v1/notify/notice-templates/{purpose}",
    tag = "notify",
    operation_id = "notify_notice_templates_reset",
    summary = "Return a notice kind to its default text",
    description = "Removes the org's own text for a notice kind: the default applies again. Idempotent.",
    params(("purpose" = String, Path, description = "Notice kind, e.g. `proposal_request`")),
    responses(
        (status = 204, description = "Reset"),
        (status = 400, description = "`field-invalid`: unknown `purpose`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
pub(super) async fn reset_notice_template(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(purpose): Path<String>,
) -> Result<Response> {
    if let Some(resp) = known_purpose(&purpose) {
        return Ok(resp);
    }
    ctx.db
        .execute_raw(stmt(
            "DELETE FROM notify_templates WHERE org_id = $1 AND purpose = $2",
            vec![org.org.id.into(), purpose.into()],
        ))
        .await
        .map_err(|_| Error::InternalServerError)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}
