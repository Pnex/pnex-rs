//! Notification endpoints (D49–D54) — channels (forms generated from
//! `field_spec`, write-only secrets), templates (preview), delivery log,
//! test sends. Same conventions as `api/flows.rs`.

use pnex_core::{
    NotifyChannel, NotifyDelivery, NotifyKindInfo, NotifyTemplate, NotifyTemplateInput, Paginated,
    PreviewInput, PreviewResult, TemplateVar,
};

use crate::api::client;
use crate::api::error::ApiError;

/// `GET /api/v1/notify/kinds` — channel catalog + field_spec
/// (source of the dynamic form, contract `notify-kinds.v1`).
pub async fn kinds() -> Result<Vec<NotifyKindInfo>, ApiError> {
    client::request_all("/api/v1/notify/kinds").await
}

/// `GET /api/v1/notify/channels` — every channel of the org, all pages
/// (secrets masked).
pub async fn list_channels() -> Result<Vec<NotifyChannel>, ApiError> {
    list_channels_filtered(None, None).await
}

/// `GET /api/v1/notify/channels[?search=&label=]` — every page, narrowed by
/// a name search and a label (D218).
pub async fn list_channels_filtered(
    search: Option<&str>,
    label: Option<&str>,
) -> Result<Vec<NotifyChannel>, ApiError> {
    let query = client::filter_query(&[("search", search), ("label", label)]);
    client::request_all(&format!("/api/v1/notify/channels{query}")).await
}

/// `GET /api/v1/notify/channels/{id}`.
pub async fn get_channel(id: &str) -> Result<NotifyChannel, ApiError> {
    client::request(
        reqwest::Method::GET,
        &format!("/api/v1/notify/channels/{id}"),
        None,
    )
    .await
}

/// `POST /api/v1/notify/channels` — creation (write-only secrets).
pub async fn create_channel(
    kind: &str,
    name: &str,
    enabled: bool,
    config: serde_json::Value,
) -> Result<NotifyChannel, ApiError> {
    client::request(
        reqwest::Method::POST,
        "/api/v1/notify/channels",
        Some(
            serde_json::json!({ "kind": kind, "name": name, "enabled": enabled, "config": config }),
        ),
    )
    .await
}

/// `PUT /api/v1/notify/channels/{id}` — `null`/missing secrets = unchanged.
pub async fn update_channel(
    id: &str,
    kind: &str,
    name: &str,
    enabled: bool,
    config: serde_json::Value,
) -> Result<NotifyChannel, ApiError> {
    client::request(
        reqwest::Method::PUT,
        &format!("/api/v1/notify/channels/{id}"),
        Some(
            serde_json::json!({ "kind": kind, "name": name, "enabled": enabled, "config": config }),
        ),
    )
    .await
}

/// `DELETE /api/v1/notify/channels/{id}` — 204.
pub async fn delete_channel(id: &str) -> Result<(), ApiError> {
    client::request(
        reqwest::Method::DELETE,
        &format!("/api/v1/notify/channels/{id}"),
        None,
    )
    .await
}

/// `POST /api/v1/notify/channels/test-draft`: tests a draft before saving
/// (204 sent; a failed send is the 502 `notify-test-failed` error).
pub async fn test_draft(
    kind: &str,
    name: &str,
    config: serde_json::Value,
    channel_id: Option<&str>,
) -> Result<(), ApiError> {
    client::request(
        reqwest::Method::POST,
        "/api/v1/notify/channels/test-draft",
        Some(serde_json::json!({
            "kind": kind,
            "name": name,
            "config": config,
            // Edited channel: its stored secrets fill the unchanged fields.
            "channel_id": channel_id,
        })),
    )
    .await
}

/// `POST /api/v1/notify/channels/{id}/test` — built-in message when
/// `template_id` is `None`, rendered template otherwise (missing vars take
/// their example declared on the server side). Logged in both cases
/// (source `test`, template_id carried in the log).
pub async fn test_channel(
    id: &str,
    template_id: Option<&str>,
    vars: std::collections::BTreeMap<String, String>,
) -> Result<(), ApiError> {
    let body = template_id
        .map(|template_id| serde_json::json!({ "template_id": template_id, "vars": vars }));
    client::request(
        reqwest::Method::POST,
        &format!("/api/v1/notify/channels/{id}/test"),
        body,
    )
    .await
}

/// Delivery journal filters (`GET /api/v1/notify/deliveries`, D86).
#[derive(Debug, Default, Clone, PartialEq)]
pub struct DeliveryFilters {
    pub channel_id: Option<String>,
    pub status: Option<String>,
    pub source: Option<String>,
    /// Full-text search.
    pub q: Option<String>,
    /// RFC 3339 bounds.
    pub from: Option<String>,
    pub to: Option<String>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

impl DeliveryFilters {
    pub(crate) fn to_query(&self) -> String {
        let mut pairs: Vec<String> = Vec::new();
        for (key, value) in [
            ("channel_id", &self.channel_id),
            ("status", &self.status),
            ("source", &self.source),
            ("q", &self.q),
            ("from", &self.from),
            ("to", &self.to),
        ] {
            if let Some(v) = value.as_deref().filter(|v| !v.trim().is_empty()) {
                pairs.push(format!("{key}={}", crate::api::media::urlencode(v.trim())));
            }
        }
        if let Some(limit) = self.limit {
            pairs.push(format!("limit={limit}"));
        }
        if let Some(offset) = self.offset {
            pairs.push(format!("offset={offset}"));
        }
        if pairs.is_empty() {
            String::new()
        } else {
            format!("?{}", pairs.join("&"))
        }
    }
}

/// `GET /api/v1/notify/deliveries` — every delivery attempt of the org.
pub async fn list_deliveries(
    filters: &DeliveryFilters,
) -> Result<Paginated<NotifyDelivery>, ApiError> {
    client::request(
        reqwest::Method::GET,
        &format!("/api/v1/notify/deliveries{}", filters.to_query()),
        None,
    )
    .await
}

/// `GET /api/v1/notify/templates` — every template of the org, all pages.
pub async fn list_templates() -> Result<Vec<NotifyTemplate>, ApiError> {
    list_templates_filtered(None, None).await
}

/// `GET /api/v1/notify/templates[?search=&label=]` — every page, narrowed
/// by a name search and a label (D218).
pub async fn list_templates_filtered(
    search: Option<&str>,
    label: Option<&str>,
) -> Result<Vec<NotifyTemplate>, ApiError> {
    let query = client::filter_query(&[("search", search), ("label", label)]);
    client::request_all(&format!("/api/v1/notify/templates{query}")).await
}

/// `POST /api/v1/notify/templates`.
pub async fn create_template(input: NotifyTemplateInput) -> Result<NotifyTemplate, ApiError> {
    client::request(
        reqwest::Method::POST,
        "/api/v1/notify/templates",
        Some(serde_json::to_value(input).unwrap_or_default()),
    )
    .await
}

/// `PUT /api/v1/notify/templates/{id}`.
pub async fn update_template(
    id: &str,
    revision: &str,
    input: NotifyTemplateInput,
) -> Result<NotifyTemplate, ApiError> {
    client::request(
        reqwest::Method::PUT,
        &client::expecting(&format!("/api/v1/notify/templates/{id}"), revision),
        Some(serde_json::to_value(input).unwrap_or_default()),
    )
    .await
}

/// `DELETE /api/v1/notify/templates/{id}` — 204.
pub async fn delete_template(id: &str) -> Result<(), ApiError> {
    client::request(
        reqwest::Method::DELETE,
        &format!("/api/v1/notify/templates/{id}"),
        None,
    )
    .await
}

/// `POST /api/v1/notify/templates/{id}/preview` — render only, never sends.
pub async fn preview_template(
    id: &str,
    vars: std::collections::BTreeMap<String, String>,
    payload: serde_json::Value,
) -> Result<PreviewResult, ApiError> {
    client::request(
        reqwest::Method::POST,
        &format!("/api/v1/notify/templates/{id}/preview"),
        Some(serde_json::to_value(PreviewInput { vars, payload }).unwrap_or_default()),
    )
    .await
}

/// Converts the editor's `{name, example}` rows into `TemplateVar`
/// (trim; empty rows ignored).
pub fn vars_from_rows(rows: Vec<(String, String)>) -> Vec<TemplateVar> {
    rows.into_iter()
        .filter(|(name, _)| !name.trim().is_empty())
        .map(|(name, example)| TemplateVar {
            name: name.trim().to_string(),
            example,
        })
        .collect()
}

/// `GET /api/v1/notify/notice-settings` — the org's channel of notice e-mails (D1068).
pub async fn notice_settings() -> Result<pnex_core::notice::NoticeSettings, ApiError> {
    client::request(reqwest::Method::GET, "/api/v1/notify/notice-settings", None).await
}

/// `PUT /api/v1/notify/notice-settings` — `None` = the system mail.
pub async fn set_notice_settings(
    channel_id: Option<uuid::Uuid>,
) -> Result<pnex_core::notice::NoticeSettings, ApiError> {
    client::request(
        reqwest::Method::PUT,
        "/api/v1/notify/notice-settings",
        Some(serde_json::json!({ "channel_id": channel_id })),
    )
    .await
}

/// `GET /api/v1/notify/notice-templates?lang=` — one text per notice kind.
pub async fn notice_templates(
    lang: &str,
) -> Result<Vec<pnex_core::notice::NoticeTemplate>, ApiError> {
    client::request_all(&format!("/api/v1/notify/notice-templates?lang={lang}")).await
}

/// `PUT /api/v1/notify/notice-templates/{purpose}` — the org's own text.
pub async fn set_notice_template(
    purpose: &str,
    revision: &str,
    subject: &str,
    body: &str,
) -> Result<pnex_core::notice::NoticeTemplate, ApiError> {
    client::request(
        reqwest::Method::PUT,
        &client::expecting(
            &format!("/api/v1/notify/notice-templates/{purpose}"),
            revision,
        ),
        Some(serde_json::json!({ "subject": subject, "body": body })),
    )
    .await
}

/// `DELETE /api/v1/notify/notice-templates/{purpose}` — back to the default.
pub async fn reset_notice_template(purpose: &str) -> Result<(), ApiError> {
    client::request(
        reqwest::Method::DELETE,
        &format!("/api/v1/notify/notice-templates/{purpose}"),
        None,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vars_from_rows_ignores_empty() {
        let vars = vars_from_rows(vec![
            ("seuil".into(), "80".into()),
            ("  ".into(), "x".into()),
            ("device".into(), "{{ msg.device }}".into()),
        ]);
        assert_eq!(vars.len(), 2);
        assert_eq!(vars[0].name, "seuil");
        assert_eq!(vars[1].example, "{{ msg.device }}");
    }
}
