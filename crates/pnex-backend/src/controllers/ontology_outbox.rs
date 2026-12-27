//! Outbox consumers (ontology.md D1061) under `/api/v1/ontology`: a named reader of the
//! change feed (D435) whose cursor the server keeps. Org from the principal (R1); an
//! application's service account reads only its scope (D433), masked by classification
//! like every ontology read (D443).

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::Json;
use loco_rs::controller::format;
use loco_rs::prelude::*;
use pnex_core::err_codes;
use pnex_core::ontology::api::{
    ChangeFeed, OutboxAck, OutboxConsumer, OutboxConsumerInput, OutboxPage,
};
use serde::Deserialize;

use super::coded_error;
use crate::auth::OrgContext;
use crate::controllers::pagination;
use crate::services::ontology::feed::FeedError;
use crate::services::ontology::outbox::{self, OutboxError};

pub fn routes() -> Routes {
    Routes::new()
        .prefix("/api/v1/ontology")
        .add("/outbox-consumers", get(list).post(create))
        .add("/outbox-consumers/{key}", put(update).delete(remove))
        .add("/outbox/{key}", get(read))
        .add("/outbox/{key}/ack", post(ack))
}

pub fn openapi() -> utoipa::openapi::OpenApi {
    #[derive(utoipa::OpenApi)]
    #[openapi(
        paths(list, create, update, remove, read, ack),
        components(schemas(OutboxConsumer, OutboxConsumerInput, OutboxPage, OutboxAck))
    )]
    struct Doc;
    <Doc as utoipa::OpenApi>::openapi()
}

/// A write mapping sends calls through a connector: it needs `connectors:use` too
/// (ontology.md D1069).
fn mapping_allowed(org: &OrgContext) -> Result<()> {
    if org.can("connectors:use") {
        return Ok(());
    }
    Err(coded_error(
        StatusCode::FORBIDDEN,
        err_codes::ACCESS_DENIED,
        "A write mapping needs the right to use the connectors.",
        None,
    ))
}

fn outbox_error(e: OutboxError) -> Result<Response> {
    match e {
        OutboxError::Invalid(field, token) => Ok(super::field_error(field, &token)),
        OutboxError::Mapping(field, token) => Ok(super::field_error(&field, &token)),
        OutboxError::NotFound => Err(coded_error(
            StatusCode::NOT_FOUND,
            err_codes::OUTBOX_CONSUMER_NOT_FOUND,
            "No outbox consumer of this key in the organization.",
            None,
        )),
        OutboxError::Taken => Err(coded_error(
            StatusCode::CONFLICT,
            err_codes::OUTBOX_CONSUMER_TAKEN,
            "An outbox consumer of this key exists already.",
            None,
        )),
        OutboxError::Feed(FeedError::InvalidCursor) => {
            Ok(super::field_error("cursor", err_codes::FIELD_INVALID))
        }
        OutboxError::Feed(FeedError::Expired) => Err(Error::InternalServerError),
        OutboxError::Feed(FeedError::Db(e)) | OutboxError::Db(e) => Err(e.into()),
    }
}

#[utoipa::path(
    get,
    path = "/api/v1/ontology/outbox-consumers",
    tag = "ontology",
    operation_id = "ontology_outbox_consumers_list",
    summary = "List the outbox consumers",
    description = "The named readers of the org's changes: the object and link types each follows and its cursor. Any member.",
    responses((status = 200, body = pnex_core::Paginated<OutboxConsumer>)),
    security(("bearer" = [], "org" = []))
)]
async fn list(State(ctx): State<AppContext>, org: OrgContext) -> Result<Response> {
    match outbox::list(&ctx.db, org.org.id).await {
        Ok(rows) => {
            let count = rows.len() as i64;
            Ok(format::json(pagination::envelope(
                "/api/v1/ontology/outbox-consumers",
                &[],
                pagination::PageParams::from(None, None),
                count,
                rows,
            ))
            .into_response())
        }
        Err(e) => outbox_error(e),
    }
}

#[utoipa::path(
    post,
    path = "/api/v1/ontology/outbox-consumers",
    tag = "ontology",
    operation_id = "ontology_outbox_consumers_create",
    summary = "Declare an outbox consumer",
    description = "Declares a named reader of the org's changes and the types it follows. It starts at the current head: it reads the changes made from now on. A `write_back` makes the server write accepted proposals to an outside tool (ontology.md D1069). Members who may write the ontology; a `write_back` also needs `connectors:use` (Admin).",
    request_body = OutboxConsumerInput,
    responses(
        (status = 201, body = OutboxConsumer),
        (status = 400, description = "`field-invalid` on `key`, `object_types`, `link_types` or `write_back.*`", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`: a `write_back` needs `connectors:use`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`outbox-consumer-taken`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn create(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Json(input): Json<OutboxConsumerInput>,
) -> Result<Response> {
    if input.write_back.is_some() {
        mapping_allowed(&org)?;
    }
    match outbox::create(&ctx.db, org.org.id, &input).await {
        Ok(c) => Ok((StatusCode::CREATED, format::json(c)).into_response()),
        Err(e) => outbox_error(e),
    }
}

#[utoipa::path(
    put,
    path = "/api/v1/ontology/outbox-consumers/{key}",
    tag = "ontology",
    operation_id = "ontology_outbox_consumers_update",
    summary = "Change the types an outbox consumer follows",
    description = "Replaces the object and link types the consumer follows and its write mapping (`write_back`, ontology.md D1069); its cursor stays. Members who may write the ontology; setting, changing or removing `write_back` also needs `connectors:use` (Admin).",
    params(("key" = String, Path, description = "Consumer key"), crate::services::item_revision::Expected),
    request_body = OutboxConsumerInput,
    responses(
        (status = 200, body = OutboxConsumer),
        (status = 400, description = "`field-invalid` on `object_types`, `link_types` or `write_back.*`", body = crate::openapi::ErrorDetail),
        (status = 403, description = "`access-denied`: `write_back` needs `connectors:use`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`outbox-consumer-not-found`", body = crate::openapi::ErrorDetail),
        (status = 409, description = "`item-version-conflict`: changed since it was read", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn update(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(key): Path<String>,
    Query(expected): Query<crate::services::item_revision::Expected>,
    Json(input): Json<OutboxConsumerInput>,
) -> Result<Response> {
    let held = expected
        .hold(&ctx.db, &format!("outbox:{}:{key}", org.org.id))
        .await?;
    // Setting, changing or removing a mapping decides what PneX writes to a tool.
    let had = match outbox::get(&ctx.db, org.org.id, &key).await {
        Ok(c) => {
            held.check(&c.revision)?;
            c.write_back
        }
        Err(e) => return outbox_error(e),
    };
    if had != input.write_back {
        mapping_allowed(&org)?;
    }
    match outbox::update(&ctx.db, org.org.id, &key, &input).await {
        Ok(c) => format::json(c),
        Err(e) => outbox_error(e),
    }
}

#[utoipa::path(
    delete,
    path = "/api/v1/ontology/outbox-consumers/{key}",
    tag = "ontology",
    operation_id = "ontology_outbox_consumers_delete",
    summary = "Remove an outbox consumer",
    description = "Removes the consumer and its cursor; the changes stay in the feed. Members who may delete in the ontology.",
    params(("key" = String, Path, description = "Consumer key")),
    responses(
        (status = 204, description = "Removed"),
        (status = 404, description = "`outbox-consumer-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn remove(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(key): Path<String>,
) -> Result<Response> {
    match outbox::delete(&ctx.db, org.org.id, &key).await {
        Ok(()) => Ok(StatusCode::NO_CONTENT.into_response()),
        Err(e) => outbox_error(e),
    }
}

#[derive(Debug, Default, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
struct ReadQuery {
    /// Changes per page, 1 to 1000 (default 500).
    #[param(value_type = Option<i64>)]
    limit: Option<String>,
}

#[utoipa::path(
    get,
    path = "/api/v1/ontology/outbox/{key}",
    tag = "ontology",
    operation_id = "ontology_outbox_read",
    summary = "Read the changes waiting for an outbox consumer",
    description = "The changes of the types the consumer follows after its cursor, oldest first, each once per page with its current state and the keys it changed. Acknowledge `next` once applied. `resync: true` = changes were purged unread: this page starts a full copy. For an application's service account, only the types of its scope. Any member, service accounts included.",
    params(("key" = String, Path, description = "Consumer key"), ReadQuery),
    responses(
        (status = 200, body = OutboxPage),
        (status = 404, description = "`outbox-consumer-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn read(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(key): Path<String>,
    Query(q): Query<ReadQuery>,
) -> Result<Response> {
    let limit = q
        .limit
        .as_deref()
        .and_then(|l| l.parse::<u64>().ok())
        .unwrap_or(500);
    // An application reads its scope, nothing else (D433).
    let app = match org.auth.service.as_ref() {
        Some(sp) => {
            match crate::services::apps::of_service_account(&ctx.db, org.org.id, sp.id).await {
                Ok(app) => app,
                Err(e) => {
                    tracing::warn!(error = %e, "application scope not read");
                    return Err(Error::InternalServerError);
                }
            }
        }
        None => None,
    };
    let scope = app
        .as_ref()
        .map(|a| (a.scope.types.as_slice(), a.scope.link_types.as_slice()));
    let page = match outbox::read(&ctx.db, org.org.id, &key, limit, scope).await {
        Ok(p) => p,
        Err(e) => return outbox_error(e),
    };
    // Masked by classification like every ontology read (crm.md D443).
    let mut feed = ChangeFeed {
        changes: page.changes,
        next: page.next,
        more: page.more,
    };
    match super::ontology::masking_for(&ctx, &org, &feed).await {
        Ok(Some(super::ontology::Masking(m, s))) => m.feed(&s, &mut feed),
        Ok(None) => {}
        Err(e) => return super::ontology::onto_error(e),
    }
    format::json(OutboxPage {
        changes: feed.changes,
        next: feed.next,
        more: feed.more,
        resync: page.resync,
    })
}

#[utoipa::path(
    post,
    path = "/api/v1/ontology/outbox/{key}/ack",
    tag = "ontology",
    operation_id = "ontology_outbox_ack",
    summary = "Acknowledge the changes an outbox consumer applied",
    description = "Moves the consumer's cursor to `up_to` (a `next` it read): never back, never past the newest change. Members who may write the ontology, service accounts included.",
    params(("key" = String, Path, description = "Consumer key")),
    request_body = OutboxAck,
    responses(
        (status = 200, body = OutboxConsumer),
        (status = 400, description = "`field-invalid` on `up_to`", body = crate::openapi::ErrorDetail),
        (status = 404, description = "`outbox-consumer-not-found`", body = crate::openapi::ErrorDetail)
    ),
    security(("bearer" = [], "org" = []))
)]
async fn ack(
    State(ctx): State<AppContext>,
    org: OrgContext,
    Path(key): Path<String>,
    Json(body): Json<OutboxAck>,
) -> Result<Response> {
    match outbox::ack(&ctx.db, org.org.id, &key, &body.up_to).await {
        Ok(c) => format::json(c),
        Err(e) => outbox_error(e),
    }
}
