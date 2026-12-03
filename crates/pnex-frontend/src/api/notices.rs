//! The caller's in-app notices (notifications.md D1067).

use pnex_core::notice::NoticeView;
use pnex_core::Paginated;

use crate::api::client;
use crate::api::error::ApiError;

/// `GET /api/v1/notices`: the newest `limit` notices.
pub async fn recent(limit: i64) -> Result<Paginated<NoticeView>, ApiError> {
    client::request(
        reqwest::Method::GET,
        &format!("/api/v1/notices?limit={limit}"),
        None,
    )
    .await
}

/// How many notices are unread: the bell's number.
pub async fn unread() -> Result<i64, ApiError> {
    let page: Paginated<NoticeView> = client::request(
        reqwest::Method::GET,
        "/api/v1/notices?unread=true&limit=1",
        None,
    )
    .await?;
    Ok(page.count)
}

/// `POST /api/v1/notices/{id}/read`, or every unread one when `id` is None.
pub async fn read(id: Option<&str>) -> Result<(), ApiError> {
    let path = match id {
        Some(id) => format!("/api/v1/notices/{id}/read"),
        None => "/api/v1/notices/read".to_string(),
    };
    client::request_opt::<()>(reqwest::Method::POST, &path, None).await?;
    Ok(())
}
