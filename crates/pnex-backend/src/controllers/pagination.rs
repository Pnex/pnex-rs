//! Pagination + search for the lists — decision D14 (docs/journal/inventory.md):
//! **all** API lists return the `{count, next, previous, results}` envelope
//! and accept a multi-field `search` parameter. Filters use the Axum
//! `Query<T>` extractor + the SeaORM paginator (`count()` /
//! `.offset().limit()`) on the SQL side when the filters push down there;
//! otherwise filter in Rust then slice.
//!
//! Parameters: `limit` (default: env var `PAGINATION_DEFAULT_LIMIT`, 10 when
//! unset — **one variable for every list**; max 100), `offset` (>= 0) and
//! `search` (case-insensitive OR over the relevant text fields of each
//! list). Invalid or out-of-range values fall back to the defaults
//! silently, never a 400.

use serde::Serialize;
use std::collections::HashMap;

pub const MAX_LIMIT: i64 = 100;
/// Single env var driving the default limit of every list.
pub const DEFAULT_LIMIT_ENV: &str = "PAGINATION_DEFAULT_LIMIT";
pub const DEFAULT_LIMIT_FALLBACK: i64 = 10;

/// Default limit shared by every list, read on each call (testable,
/// follows env changes of the process).
pub fn default_limit() -> i64 {
    std::env::var(DEFAULT_LIMIT_ENV)
        .ok()
        .and_then(|v| v.parse::<i64>().ok())
        .filter(|l| *l >= 1)
        .unwrap_or(DEFAULT_LIMIT_FALLBACK)
        .min(MAX_LIMIT)
}

/// `limit`/`offset` query of a plain paginated list (D240).
#[derive(Debug, Default, serde::Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct PageQuery {
    #[param(value_type = Option<i64>)]
    pub limit: Option<String>,
    #[param(value_type = Option<i64>)]
    pub offset: Option<String>,
}

impl PageQuery {
    pub fn page(&self) -> PageParams {
        PageParams::from(self.limit.as_deref(), self.offset.as_deref())
    }
}

/// `limit`/`offset` query of a paginated list with a label filter (D218).
#[derive(Debug, Default, serde::Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct LabeledPageQuery {
    #[param(value_type = Option<i64>)]
    pub limit: Option<String>,
    #[param(value_type = Option<i64>)]
    pub offset: Option<String>,
    /// Label filter `name` / `name:value` (D218), several comma-separated terms all required.
    pub label: Option<String>,
    /// Part of the name (case-insensitive).
    pub search: Option<String>,
}

impl LabeledPageQuery {
    pub fn page(&self) -> PageParams {
        PageParams::from(self.limit.as_deref(), self.offset.as_deref())
    }

    /// The `label` and `search` filters as envelope filters (kept in the page links).
    pub fn filters(&self) -> Vec<(String, String)> {
        [("label", &self.label), ("search", &self.search)]
            .into_iter()
            .filter_map(|(k, v)| {
                v.as_deref()
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                    .map(|v| (k.to_string(), v.to_string()))
            })
            .collect()
    }

    /// Uuid rows of `kind` that carry the labels and whose name holds the
    /// search; `None` without a filter.
    pub async fn uuids(
        &self,
        db: &sea_orm::DatabaseConnection,
        org_id: i64,
        kind: &str,
    ) -> Result<Option<Vec<uuid::Uuid>>, axum::response::Response> {
        use axum::response::IntoResponse;
        let labeled = label_ids(db, org_id, self.label.as_deref(), kind).await?;
        let named = match self
            .search
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(term) => crate::services::resources::labels::name_ids(db, org_id, kind, term)
                .await
                .map_err(|_| axum::http::StatusCode::INTERNAL_SERVER_ERROR.into_response())?,
            None => None,
        };
        let ids = match (labeled, named) {
            (Some(a), Some(b)) => Some(a.into_iter().filter(|i| b.contains(i)).collect()),
            (a, b) => a.or_else(|| b.map(|s| s.into_iter().collect())),
        };
        Ok(ids.map(|ids: Vec<String>| parse_ids(&ids)))
    }
}

/// Requested page, after clamping.
#[derive(Debug, Clone, Copy)]
pub struct PageParams {
    pub limit: i64,
    pub offset: i64,
}

impl PageParams {
    /// From raw parameters (`Option<String>` of the extractors): non-numeric
    /// or `< 1` gives the default, `> MAX_LIMIT` is clamped, a negative
    /// offset becomes 0.
    pub fn from(limit: Option<&str>, offset: Option<&str>) -> Self {
        let limit = limit
            .and_then(|v| v.parse::<i64>().ok())
            .filter(|l| *l >= 1)
            .unwrap_or_else(default_limit)
            .min(MAX_LIMIT);
        let offset = offset
            .and_then(|v| v.parse::<i64>().ok())
            .filter(|o| *o >= 0)
            .unwrap_or(0);
        Self { limit, offset }
    }

    /// From a multi-valued raw query map (see `raw_query_map`).
    pub fn from_map(map: &HashMap<String, Vec<String>>) -> Self {
        let first = |k: &str| map.get(k).and_then(|v| v.first().map(String::as_str));
        Self::from(first("limit"), first("offset"))
    }

    /// Offset of the next page, `None` on the last page.
    pub fn next_offset(&self, count: i64) -> Option<i64> {
        (self.offset + self.limit < count).then_some(self.offset + self.limit)
    }

    /// Offset of the previous page, `None` on the first page.
    pub fn previous_offset(&self) -> Option<i64> {
        (self.offset > 0).then_some((self.offset - self.limit).max(0))
    }

    /// `skip`/`take` bounds to slice an already filtered Vec in Rust.
    pub fn slice(&self, len: usize) -> (usize, usize) {
        let skip = (self.offset as usize).min(len);
        let take = (self.limit as usize).min(len - skip);
        (skip, take)
    }
}

/// Rust-side multi-field search: the term must appear in one of the given
/// values (case-insensitive OR).
pub fn rust_search_match(search: &Option<String>, haystacks: &[&str]) -> bool {
    match search.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(term) => {
            let term = term.to_lowercase();
            haystacks.iter().any(|h| h.to_lowercase().contains(&term))
        }
        None => true,
    }
}

// ───────────────────────── SQL-side variant ─────────────────────────
//
// Hot lists push filters + LIMIT/OFFSET + COUNT into SQL and hydrate only
// the page: `lower(col) LIKE pattern ESCAPE '\'` with a lowercased,
// wildcard-escaped pattern.

/// LIKE escape character shared by every SQL search.
pub const LIKE_ESCAPE: char = '\\';

/// `%term%` pattern (trimmed, lowercased, LIKE wildcards escaped) of the
/// `search` parameter — `None` when absent/blank (no filter), same
/// semantics as [`rust_search_match`].
pub fn sql_search_pattern(search: Option<&str>) -> Option<String> {
    let term = search.map(str::trim).filter(|s| !s.is_empty())?;
    let mut out = String::from("%");
    for c in term.to_lowercase().chars() {
        if matches!(c, '\\' | '%' | '_') {
            out.push(LIKE_ESCAPE);
        }
        out.push(c);
    }
    out.push('%');
    Some(out)
}

/// Case-insensitive containment `lower(col) LIKE pattern ESCAPE '\'`.
pub fn sql_contains(
    col: impl sea_orm::sea_query::IntoColumnRef,
    pattern: &str,
) -> sea_orm::sea_query::SimpleExpr {
    use sea_orm::sea_query::{Expr, ExprTrait, Func, LikeExpr};
    Expr::expr(Func::lower(Expr::col(col)))
        .like(LikeExpr::new(pattern.to_string()).escape(LIKE_ESCAPE))
}

/// D218 list filter `label=name` / `label=name:value` for one kind:
/// `Ok(None)` without filter, `Ok(Some(ids))` the stringified PKs carrying
/// the label, `Err` a ready response (400 on the `label` field, or 500).
pub async fn label_ids(
    db: &sea_orm::DatabaseConnection,
    org_id: i64,
    raw: Option<&str>,
    kind: &str,
) -> Result<Option<Vec<String>>, axum::response::Response> {
    use crate::services::resources::labels::{list_filter, ListLabelFilterError};
    use axum::response::IntoResponse;
    match list_filter(db, org_id, raw, kind).await {
        Ok(ids) => Ok(ids.map(|set| set.into_iter().collect())),
        Err(ListLabelFilterError::Invalid(reason)) => Err(super::field_error("label", &reason)),
        Err(ListLabelFilterError::Db(_)) => {
            Err(axum::http::StatusCode::INTERNAL_SERVER_ERROR.into_response())
        }
    }
}

/// PKs of a label filter parsed to the table's id type.
pub fn parse_ids<T: std::str::FromStr>(ids: &[String]) -> Vec<T> {
    ids.iter().filter_map(|i| i.parse().ok()).collect()
}

/// `COUNT(*)` of the filtered select + its page (`OFFSET`/`LIMIT`); the
/// caller sets the ORDER BY before.
pub async fn sql_page<E>(
    db: &sea_orm::DatabaseConnection,
    select: sea_orm::Select<E>,
    page: PageParams,
) -> Result<(i64, Vec<E::Model>), sea_orm::DbErr>
where
    E: sea_orm::EntityTrait,
    E::Model: Sync,
{
    use sea_orm::{PaginatorTrait, QuerySelect};
    let count = select.clone().count(db).await? as i64;
    if page.offset >= count {
        return Ok((count, Vec::new()));
    }
    let rows = select
        .offset(page.offset as u64)
        .limit(page.limit as u64)
        .all(db)
        .await?;
    Ok((count, rows))
}

/// Raw-SQL twin of [`sql_page`]'s count: `SELECT COUNT(*) <from_where>`
/// (`FROM … WHERE …`, same bound values as the page query).
pub async fn sql_count(
    db: &sea_orm::DatabaseConnection,
    from_where: &str,
    values: Vec<sea_orm::Value>,
) -> Result<i64, sea_orm::DbErr> {
    use sea_orm::ConnectionTrait;
    let row = db
        .query_one_raw(sea_orm::Statement::from_sql_and_values(
            sea_orm::DatabaseBackend::Postgres,
            format!("SELECT COUNT(*) AS n {from_where}"),
            values,
        ))
        .await?;
    Ok(match row {
        Some(r) => r.try_get::<i64>("", "n")?,
        None => 0,
    })
}

/// Paginated envelope with relative `next`/`previous` links (path and
/// filters kept). `filters`: active key/value pairs, limit/offset excluded.
pub fn envelope<T: Serialize>(
    path: &str,
    filters: &[(String, String)],
    page: PageParams,
    count: i64,
    results: Vec<T>,
) -> serde_json::Value {
    let link = |offset: i64| {
        let mut pairs: Vec<String> = filters
            .iter()
            .map(|(k, v)| format!("{k}={}", urlencode(v)))
            .collect();
        pairs.push(format!("limit={}", page.limit));
        pairs.push(format!("offset={offset}"));
        format!("{path}?{}", pairs.join("&"))
    };
    serde_json::json!({
        "count": count,
        "next": page.next_offset(count).map(link),
        "previous": page.previous_offset().map(link),
        "results": results,
    })
}

/// D14 response of one page of an already filtered in-memory list (the
/// single slicing helper; growing lists use [`sql_page`] instead).
pub fn paged<T: Serialize>(
    path: &str,
    filters: &[(String, String)],
    page: PageParams,
    all: Vec<T>,
) -> loco_rs::Result<axum::response::Response> {
    let count = all.len() as i64;
    let (skip, take) = page.slice(all.len());
    let rows: Vec<T> = all.into_iter().skip(skip).take(take).collect();
    loco_rs::controller::format::json(envelope(path, filters, page, count, rows))
}

/// Minimal percent-encoding of filter values in the links.
pub(crate) fn urlencode(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char);
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_clamp() {
        // Env-driven default (absent here) → fallback 10, everywhere.
        assert_eq!(PageParams::from(None, None).limit, default_limit());
        assert_eq!(default_limit(), DEFAULT_LIMIT_FALLBACK);
        // invalid/negative limit → default; > 100 → clamp.
        assert_eq!(PageParams::from(Some("0"), None).limit, default_limit());
        assert_eq!(PageParams::from(Some("-3"), None).limit, default_limit());
        assert_eq!(PageParams::from(Some("abc"), None).limit, default_limit());
        assert_eq!(PageParams::from(Some("500"), None).limit, MAX_LIMIT);
        assert_eq!(PageParams::from(Some("2"), None).limit, 2);
        // negative/invalid offset → 0.
        assert_eq!(PageParams::from(None, Some("-5")).offset, 0);
        assert_eq!(PageParams::from(None, Some("zz")).offset, 0);
        assert_eq!(PageParams::from(None, Some("42")).offset, 42);
    }

    #[test]
    fn rust_multi_field_search() {
        let search = Some("RELAY".to_string());
        assert!(rust_search_match(&search, &["relay_1ch", "actuator"]));
        // Case-insensitive.
        assert!(rust_search_match(&Some("1ch".into()), &["relay_1ch"]));
        assert!(!rust_search_match(&Some("zzz".into()), &["relay_1ch"]));
        // Absent/empty → no filter.
        assert!(rust_search_match(&None, &[]));
        assert!(rust_search_match(
            &Some("   ".into()),
            &["quoi que ce soit"]
        ));
    }

    #[test]
    fn navigation_offsets() {
        let page = PageParams {
            limit: 20,
            offset: 0,
        };
        assert_eq!(page.next_offset(40), Some(20));
        assert_eq!(page.previous_offset(), None);

        let page = PageParams {
            limit: 20,
            offset: 20,
        };
        assert_eq!(page.next_offset(40), None, "40 items = last page in 2×20");
        assert_eq!(page.previous_offset(), Some(0));

        let page = PageParams {
            limit: 20,
            offset: 40,
        };
        assert_eq!(page.next_offset(41), None, "incomplete last page");
        assert_eq!(page.previous_offset(), Some(20));

        // offset "in the middle of nowhere": previous brings back to a real page.
        let page = PageParams {
            limit: 20,
            offset: 55,
        };
        assert_eq!(page.previous_offset(), Some(35));
    }

    #[test]
    fn sql_search_pattern_escapes_wildcards() {
        assert_eq!(sql_search_pattern(None), None);
        assert_eq!(sql_search_pattern(Some("   ")), None);
        assert_eq!(
            sql_search_pattern(Some(" Relay ")).as_deref(),
            Some("%relay%")
        );
        assert_eq!(
            sql_search_pattern(Some("100%_a\\b")).as_deref(),
            Some("%100\\%\\_a\\\\b%")
        );
    }

    #[test]
    fn slice_does_not_overflow() {
        let page = PageParams {
            limit: 20,
            offset: 30,
        };
        assert_eq!(
            page.slice(35),
            (30, 5),
            "take bounded by the end of the Vec"
        );
        let page = PageParams {
            limit: 20,
            offset: 50,
        };
        assert_eq!(page.slice(35), (35, 0), "offset beyond → empty");
    }

    #[test]
    fn envelope_keeps_the_filters() {
        let page = PageParams {
            limit: 2,
            offset: 0,
        };
        let body = envelope(
            "/api/v1/devices",
            &[("device_type".into(), "sen sor".into())],
            page,
            5,
            vec!["a"],
        );
        assert_eq!(body["count"], 5);
        assert_eq!(
            body["next"].as_str().unwrap(),
            "/api/v1/devices?device_type=sen%20sor&limit=2&offset=2"
        );
        assert!(body["previous"].is_null());
        assert_eq!(body["results"], serde_json::json!(["a"]));
    }
}
