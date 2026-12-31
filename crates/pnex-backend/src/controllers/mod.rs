pub mod agent_artifacts;
pub mod agent_runs;
pub mod agents;
pub mod ai;
pub mod ai_instructions;
pub mod analysis;
pub mod annotation_layers;
pub mod apps;
/// Board profiles (/api/v1/boards catalogue — pinout editor + wizard).
pub mod boards;
pub mod branches;
pub mod builds;
pub mod camera_recordings;
/// Cameras settings + recorded segments API (D76/D79).
pub mod cameras;
pub mod cases;
pub mod charts;
/// Pipelines (pipelines.md D571).
pub mod connectors;
pub mod controls;
pub mod dashboard;
pub mod dashboards;
/// Datasets (pipelines.md D569).
pub mod datasets;
pub mod detection_rules;
pub mod device_link;
pub mod devices;
pub mod doc_comments;
pub mod docs;
/// Edge references — WiFi credentials + PNeX server hosts (device wizard).
pub mod edge_agents;
pub mod edge_refs;
pub mod environments;
/// JSON events stored as OpenObserve logs (D84).
pub mod events;
/// Browser agents API (browser-agents.md D254–D269).
pub mod extension;
pub mod external_ids;
pub mod firmware_projects;
pub mod flow_api;
pub mod flow_cluster;
pub mod flows;
pub mod fluid_mixtures;
pub mod functions;
pub mod geo;
/// Global typeahead across the org's objects (D69).
pub mod global_search;
pub mod governance;
pub mod health;
pub mod hooks;
/// Access management API (iam.md §8).
pub mod iam;
pub mod image_registries;
pub mod internal_flow;
/// Internal websocket delivery endpoint (flow runtime / loopback).
pub mod internal_notify;
pub mod kits;
/// Time ranges (media.md D169).
pub mod lab;
pub mod lineage;
pub mod mailboxes;
pub mod manifests;
pub mod market_decisions;
pub mod markets;
pub mod mcp;
pub mod media;
/// Vision model registry (D81) + internal model fetch for the flow runtime.
pub mod media_ingest;
pub mod memory;
pub mod meta;
pub mod ml_models;
pub mod mt5;
pub mod named_requests;
pub mod navigations;
pub mod notebooks;
/// Notifications (D49–D54) — CRUD channels/templates + test/preview/journal.
pub mod notices;
pub mod notify;
pub mod oauth2;
pub mod object_sets;
pub mod ontology;
pub mod ontology_feed;
pub mod ontology_outbox;
pub mod orgs;
pub mod ota;
pub mod outposts;
pub mod pagination;
pub mod pins;
pub mod pipelines;
pub mod pois;
pub mod processes;
pub mod proposals;
pub mod public_tours;
pub mod qr_tags;
/// Cross-cutting organization layer (D42) — kind-agnostic endpoints.
pub mod resources;
pub mod revisions;
pub mod row_policies;
pub mod rules;
pub mod runners;
pub mod scenarios;
pub mod scim;
/// Org secrets vault (D110–D118).
pub mod secrets;
pub mod stations;
/// Site navigation rules, test runs and their journal (agents.md D323–D326).
pub mod stitch_jobs;
/// System: O2 retention/cleanup + platform status (D72).
pub mod system;
pub mod system_mail;
/// Topic taxonomies (media.md D168).
pub mod taxonomies;
pub mod thermo;
pub mod time_ranges;
pub mod tours;
pub mod user_info;
pub mod visualization;
pub mod viz_widgets;
pub mod voice_id;
pub mod web_search;
/// Camera uplink + browser live view (vision.md D73/D75).
pub mod ws_camera;
pub mod ws_device;
pub mod ws_doc;
/// Browser agent link `/ws/extension` (D262).
pub mod ws_extension;
/// Media link of capture boxes (media.md D160, lot 6b).
pub mod ws_media;
/// Notifications WS bus (`websocket` channel, D51).
pub mod ws_notify;
pub mod ws_stations;
pub mod ws_ticket;

/// Unknown route under `/api/`: a coded 404, never the application's HTML
/// page (the static fallback serves `index.html` to every other path).
pub(crate) async fn api_route_not_found() -> loco_rs::Error {
    coded_error(
        axum::http::StatusCode::NOT_FOUND,
        pnex_core::err_codes::API_ROUTE_NOT_FOUND,
        "No such API route.",
        None,
    )
}

/// 500 of a database failure, the cause logged (never sent to the client).
pub(crate) fn db_error(e: sea_orm::DbErr) -> loco_rs::Error {
    tracing::error!(error = %e, "database error");
    loco_rs::Error::InternalServerError
}

/// Error answer of the API: machine `code` (resolved by the frontend to
/// `err-<code>`), canonical English `description`, optional fluent `args`.
pub(crate) fn coded_error(
    status: axum::http::StatusCode,
    code: &str,
    description: impl Into<String>,
    args: Option<serde_json::Value>,
) -> loco_rs::Error {
    loco_rs::Error::CustomError(
        status,
        loco_rs::controller::ErrorDetail {
            error: Some(code.to_string()),
            description: Some(description.into()),
            errors: args.map(|a| serde_json::json!({ "args": a })),
        },
    )
}

/// `field-invalid` answer (D239): `errors.fields = {"<field>": "<token>"}`,
/// machine tokens (`required`, `max_length:255`…).
pub(crate) fn fields_error(
    status: axum::http::StatusCode,
    fields: serde_json::Map<String, serde_json::Value>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let body = loco_rs::controller::ErrorDetail {
        error: Some(pnex_core::err_codes::FIELD_INVALID_BODY.to_string()),
        description: Some("one or more fields are invalid".to_string()),
        errors: Some(serde_json::json!({ "fields": fields })),
    };
    (status, axum::Json(body)).into_response()
}

/// Single-field `field-invalid` 400.
pub(crate) fn field_error(field: &str, token: &str) -> axum::response::Response {
    let mut fields = serde_json::Map::new();
    fields.insert(field.to_string(), token.into());
    fields_error(axum::http::StatusCode::BAD_REQUEST, fields)
}

/// The answer to a creation whose `key` cannot be given (D1350).
pub(crate) async fn key_refused(
    db: &sea_orm::DatabaseConnection,
    table: &'static str,
    org_id: i64,
    key: Option<&str>,
) -> loco_rs::Result<Option<axum::response::Response>> {
    use crate::services::object_keys::{refusal, KeyRefusal};
    use pnex_core::err_codes;
    match refusal(db, table, org_id, key).await? {
        None => Ok(None),
        Some(KeyRefusal::Invalid) => Ok(Some(field_error("key", err_codes::FIELD_INVALID))),
        Some(KeyRefusal::Taken) => Err(coded_error(
            axum::http::StatusCode::CONFLICT,
            err_codes::OBJECT_KEY_TAKEN,
            "another object of this kind in the organisation already has this key",
            None,
        )),
    }
}

/// Document violations 400 (D239): `code` names the document kind
/// (`flow-invalid`, `dashboard-invalid`…), `errors.violations` the list.
pub(crate) fn violations_error(
    code: &str,
    violations: impl serde::Serialize,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let body = loco_rs::controller::ErrorDetail {
        error: Some(code.to_string()),
        description: Some("the document is invalid".to_string()),
        errors: Some(serde_json::json!({ "violations": violations })),
    };
    (axum::http::StatusCode::BAD_REQUEST, axum::Json(body)).into_response()
}

/// Axum extractor rejections (unreadable JSON body, unknown enum value,
/// bad query or path) answer `text/plain`: rewrite them into the
/// contract's `ErrorDetail` (D239) with code `request-invalid`, the
/// rejection text as description.
pub(crate) async fn rejection_to_error_detail(
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    use axum::http::{header::CONTENT_TYPE, StatusCode};
    use axum::response::IntoResponse;
    let res = next.run(req).await;
    let rejection_status = [
        StatusCode::BAD_REQUEST,
        StatusCode::PAYLOAD_TOO_LARGE,
        StatusCode::UNSUPPORTED_MEDIA_TYPE,
        StatusCode::UNPROCESSABLE_ENTITY,
    ]
    .contains(&res.status());
    let plain = res
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.starts_with("text/plain"));
    if !(rejection_status && plain) {
        return res;
    }
    let status = res.status();
    let text = axum::body::to_bytes(res.into_body(), 16 * 1024)
        .await
        .unwrap_or_default();
    let body = loco_rs::controller::ErrorDetail {
        error: Some(pnex_core::err_codes::REQUEST_INVALID.to_string()),
        description: Some(String::from_utf8_lossy(&text).into_owned()),
        errors: None,
    };
    (status, axum::Json(body)).into_response()
}
