//! Declarative ontology query (D185): a start set (type, ids, title,
//! property filters, effective labels, containment), then up to
//! [`MAX_HOPS`] link traversals, all evaluated "as of" one instant, then a
//! page. One parameterized SQL statement per call: values are always bound,
//! keys are checked against the type charset before entering the text.

use pnex_core::err_codes::FIELD_INVALID;
use pnex_core::ontology::api::{
    Direction, FilterOp, Hop, OntologyQuery, QueryResult, QueryRow, MAX_HOPS, QUERY_LIMIT_MAX,
};
use pnex_core::ontology::flow::LINKS_PER_ROW_MAX;
use pnex_core::ontology::schema::{list_filter, money_filter, valid_key};
use sea_orm::prelude::DateTimeWithTimeZone;
use sea_orm::{
    ConnectionTrait, DatabaseConnection, FromQueryResult, Statement, TransactionTrait,
    Value as DbValue,
};
use serde_json::Value;

use super::objects::view;
use super::{invalid, parse_instant, schema, Result};
use crate::models::_entities::objects;

pub(super) const DEFAULT_LIMIT: u64 = 50;
/// Link types joined to the rows of one query (as the flow node).
const WITH_LINKS_MAX: usize = 8;
/// Conditions of a query that reads whole entities: each one walks the links again.
const WHOLE_MAX: usize = 8;
/// Longest statement of a read of whole entities.
const TIMEOUT_MS: u32 = 5_000;
/// Records read to count entities past the page: more, and the count is left out.
const ENTITIES_MAX: i64 = 10_000;

#[derive(Clone)]
pub(super) struct Sql {
    pub(super) params: Vec<DbValue>,
}

impl Sql {
    /// Binds a value, returns its placeholder.
    pub(super) fn bind(&mut self, v: impl Into<DbValue>) -> String {
        self.params.push(v.into());
        format!("${}", self.params.len())
    }
}

/// Objects: alive at `at` unless archived before it. Their `valid_from` is
/// when they were recorded, not when the real thing started, so it does
/// not filter (a link may start before its ends were recorded).
pub(super) fn object_validity(at: &str, archived: bool) -> String {
    if archived {
        "TRUE".into()
    } else {
        format!("(o.valid_to IS NULL OR o.valid_to > {at})")
    }
}

/// SQL of the property holding an object's knowledge time (D915): the one
/// its type declares, `known_at` otherwise. Keys are checked identifiers.
pub(super) fn known_at_key(s: &super::OrgSchema) -> String {
    let declared: Vec<String> = s
        .types
        .iter()
        .filter_map(|(t, _, _)| {
            let k = t.times.known_property.as_deref()?;
            (valid_key(&t.key) && valid_key(k)).then(|| format!("WHEN '{}' THEN '{k}'", t.key))
        })
        .collect();
    match declared.is_empty() {
        true => format!("'{}'", pnex_core::ontology::DEFAULT_KNOWN_AT),
        false => format!(
            "(CASE o.type_key {} ELSE '{}' END)",
            declared.join(" "),
            pnex_core::ontology::DEFAULT_KNOWN_AT
        ),
    }
}

/// Objects as known at `at` (markets-research.md D900): title and
/// properties replayed from `object_versions`; an object whose own
/// knowledge time (D915) is later is left out (reference objects, without
/// one, stay whatever their creation date).
pub(super) fn objects_as_of(at: &str, known: &str) -> String {
    format!(
        "(SELECT o.id, o.org_id, o.type_key, o.type_version, \
           COALESCE(v.title, o.title) AS title, o.native_id, \
           COALESCE(v.properties, o.properties) AS properties, o.source_ref, \
           COALESCE(v.ai_generated, o.ai_generated) AS ai_generated, \
           CASE WHEN v.title IS NULL THEN o.ai_model ELSE v.ai_model END AS ai_model, \
           CASE WHEN v.title IS NULL THEN o.approved_by ELSE v.approved_by END AS approved_by, \
           o.valid_from, o.valid_to, o.version, o.created_at, o.updated_at, o.erased_at \
         FROM objects o LEFT JOIN LATERAL (\
           SELECT title, properties, ai_generated, ai_model, approved_by FROM object_versions w \
           WHERE w.object_id = o.id AND w.at <= {at} ORDER BY w.at DESC LIMIT 1) v ON TRUE \
         WHERE (COALESCE(v.properties, o.properties) ->> {known}) IS NULL \
            OR (COALESCE(v.properties, o.properties) ->> {known})::timestamptz <= {at})"
    )
}

/// A link as known at `at` (D913): its last recorded state then decides.
/// The link's last recorded state at `at` (D913), valid at `valid` (D912).
pub(super) fn known_link(alias: &str, at: &str, valid: &str) -> String {
    format!(
        "(SELECT v.valid_from <= {valid} AND (v.valid_to IS NULL OR v.valid_to > {valid}) AND NOT v.erased \
          FROM link_versions v WHERE v.edge_id = {alias}.id AND v.at <= {at} \
          ORDER BY v.at DESC LIMIT 1) IS TRUE"
    )
}

pub(super) fn validity(alias: &str, at: &str, archived: bool) -> String {
    if archived {
        format!("{alias}.valid_from <= {at}")
    } else {
        format!(
            "{alias}.valid_from <= {at} AND ({alias}.valid_to IS NULL OR {alias}.valid_to > {at})"
        )
    }
}

/// SQL true for an object `o` the caller reads at `at`.
pub(super) fn seen(
    sql: &mut Sql,
    hide: &super::redact::Redaction,
    at: &str,
    archived: bool,
    past: bool,
) -> String {
    // Marked objects the caller is not cleared for are no row and no count (governance.md
    // D801). They leave at every step, not at the end: a filter matching one would else be
    // answered by what it is linked to (SEC-126).
    let mut live = object_validity(at, archived);
    if let Some(hidden) = hide.objects.as_ref().filter(|h| !h.is_empty()) {
        let p = sql.bind(hidden.iter().cloned().collect::<Vec<String>>());
        live.push_str(&format!(" AND NOT (o.id::text = ANY({p}))"));
    }
    // The row policies (D1442) leave at every step too. A past read compares the value of
    // today: who lost an object does not read it through its past.
    if let Some(rules) = &hide.rows {
        let row = if past { "c" } else { "o" };
        let within = super::row_policies::within(rules, row, |v| sql.bind(v));
        live.push_str(&match past {
            true => format!(" AND EXISTS (SELECT 1 FROM objects c WHERE c.id = o.id AND {within})"),
            false => format!(" AND {within}"),
        });
    }
    live
}

pub(super) fn filter_sql(
    sql: &mut Sql,
    f: &pnex_core::ontology::api::PropertyFilter,
    i: usize,
) -> Result<String> {
    let field = |n: &str| format!("filters.{i}.{n}");
    if let Some(system) = pnex_core::ontology::external::external_system(&f.key) {
        return external_filter(sql, f, system, &field);
    }
    if !valid_key(&f.key) {
        return Err(invalid(field("key"), FIELD_INVALID));
    }
    let k = &f.key;
    // `id eq`: one object by its id (a flow reading the object of an action).
    if k == "id" && f.op == FilterOp::Eq {
        let id = f
            .value
            .as_str()
            .and_then(|v| uuid::Uuid::parse_str(v.trim()).ok())
            .ok_or_else(|| invalid(field("value"), pnex_core::err_codes::FIELD_INVALID_UUID))?;
        return Ok(format!("o.id = {}", sql.bind(id)));
    }
    let text = |v: &Value| {
        v.as_str()
            .map(str::to_string)
            .unwrap_or_else(|| v.to_string())
    };
    Ok(match f.op {
        FilterOp::Exists => format!("o.properties ? '{k}'"),
        FilterOp::Missing => format!("NOT (o.properties ? '{k}')"),
        // `list_filter` put the values in their stored form (D1445).
        FilterOp::ContainsAll | FilterOp::ContainsAny
            if !f
                .value
                .as_array()
                .is_some_and(|a| !a.is_empty() && a.len() <= 500) =>
        {
            return Err(invalid(field("value"), FIELD_INVALID));
        }
        FilterOp::ContainsAll => {
            let p = sql.bind(f.value.to_string());
            format!("(o.properties -> '{k}') @> {p}::jsonb")
        }
        FilterOp::ContainsAny => {
            let p = sql.bind(f.value.to_string());
            format!(
                "(jsonb_typeof(o.properties -> '{k}') = 'array' AND EXISTS (\
                 SELECT 1 FROM jsonb_array_elements(o.properties -> '{k}') e \
                 WHERE e IN (SELECT jsonb_array_elements({p}::jsonb))))"
            )
        }
        FilterOp::In => {
            let Some(values) = f.value.as_array().filter(|a| a.len() <= 500) else {
                return Err(invalid(field("value"), FIELD_INVALID));
            };
            let p = sql.bind(values.iter().map(text).collect::<Vec<String>>());
            format!("(o.properties ->> '{k}') = ANY({p})")
        }
        FilterOp::Eq | FilterOp::Ne => {
            let mut is = |v: &Value| {
                let doc = sql.bind(serde_json::json!({ k: v }).to_string());
                format!("o.properties @> {doc}::jsonb")
            };
            let mut p = is(&f.value);
            // A value typed in a form is text: it also finds the number or the boolean it says.
            let said = f.value.as_str().map(serde_json::from_str::<Value>);
            if let Some(Ok(v @ (Value::Number(_) | Value::Bool(_)))) = said {
                p = format!("({p} OR {})", is(&v));
            }
            if f.op == FilterOp::Eq {
                p
            } else {
                format!("NOT ({p})")
            }
        }
        FilterOp::Contains => {
            let pat = pnex_core::fold::escape_like(&pnex_core::fold::fold(&text(&f.value)));
            let p = sql.bind(format!("%{pat}%"));
            // Accent-insensitive (crm.md D447), like the title search.
            let col = pnex_core::fold::sql(&format!("(o.properties ->> '{k}')"));
            format!("{col} LIKE {p}")
        }
        FilterOp::StartsWith => {
            let pat = pnex_core::fold::escape_like(&text(&f.value));
            let p = sql.bind(format!("{pat}%"));
            format!("(o.properties ->> '{k}') LIKE {p}")
        }
        FilterOp::Lt | FilterOp::Lte | FilterOp::Gt | FilterOp::Gte => {
            let op = match f.op {
                FilterOp::Lt => "<",
                FilterOp::Lte => "<=",
                FilterOp::Gt => ">",
                _ => ">=",
            };
            if let Some(m) = pnex_core::ontology::schema::Money::parse(&f.value) {
                let (cur, n) = (sql.bind(m.currency), sql.bind(m.amount));
                return Ok(format!(
                    "(CASE WHEN o.properties -> '{k}' ->> 'currency' = {cur} \
                      AND jsonb_typeof(o.properties -> '{k}' -> 'amount') = 'number' \
                     THEN (o.properties -> '{k}' ->> 'amount')::double precision {op} {n} \
                     ELSE FALSE END)"
                ));
            }
            match f.value.as_f64() {
                Some(n) => {
                    let p = sql.bind(n);
                    format!(
                        "(jsonb_typeof(o.properties -> '{k}') = 'number' \
                         AND (o.properties ->> '{k}')::double precision {op} {p})"
                    )
                }
                // Dates and texts compare as text (ISO dates sort right).
                None => {
                    let p = sql.bind(text(&f.value));
                    format!("(o.properties ->> '{k}') {op} {p}")
                }
            }
        }
    })
}

/// A filter on a link type: objects linked to the value, in either
/// direction. `eq`/`in` an object id, `ne` not linked to it, `exists`/`missing`
/// any such link; other operators mean nothing on a link and are refused.
pub(super) fn link_filter(
    sql: &mut Sql,
    f: &pnex_core::ontology::api::PropertyFilter,
    i: usize,
    org: &str,
    valid: &str,
) -> Result<String> {
    let rel = sql.bind(f.key.clone());
    let any = |cond: &str| {
        format!(
            "EXISTS (SELECT 1 FROM resource_edges le WHERE le.org_id = {org} \
             AND le.relation = {rel} AND {valid} AND {cond})"
        )
    };
    Ok(match f.op {
        FilterOp::Exists => any("(le.source_object_id = o.id OR le.target_object_id = o.id)"),
        FilterOp::Missing => format!(
            "NOT {}",
            any("(le.source_object_id = o.id OR le.target_object_id = o.id)")
        ),
        FilterOp::Eq | FilterOp::Ne | FilterOp::In => {
            let values = match f.op {
                FilterOp::In => f.value.as_array().cloned().unwrap_or_default(),
                _ => vec![f.value.clone()],
            };
            let ids = values
                .iter()
                .map(|v| {
                    v.as_str()
                        .and_then(|v| uuid::Uuid::parse_str(v.trim()).ok())
                })
                .collect::<Option<Vec<_>>>()
                .filter(|ids| !ids.is_empty() && ids.len() <= 500)
                .ok_or_else(|| {
                    invalid(
                        format!("filters.{i}.value"),
                        pnex_core::err_codes::FIELD_INVALID_UUID,
                    )
                })?;
            let p = sql.bind(ids);
            let linked = any(&format!(
                "((le.source_object_id = o.id AND le.target_object_id = ANY({p})) \
                 OR (le.target_object_id = o.id AND le.source_object_id = ANY({p})))"
            ));
            match f.op {
                FilterOp::Ne => format!("NOT {linked}"),
                _ => linked,
            }
        }
        _ => return Err(invalid(format!("filters.{i}.op"), FIELD_INVALID)),
    })
}

/// The stored hops of `traverse`: a composed link (D1451) unfolds into its path, read from its
/// other end when the hop goes `in`. Each object on the way keeps the reader's rules.
fn traversal(s: &super::OrgSchema, traverse: &[Hop]) -> Result<Vec<Hop>> {
    let mut hops = Vec::new();
    for (i, hop) in traverse.iter().enumerate() {
        let Some(lt) = s.link_type(&hop.link_type) else {
            return Err(invalid(format!("traverse.{i}.link_type"), FIELD_INVALID));
        };
        match (lt.path.is_empty(), hop.direction) {
            (true, _) => hops.push(hop.clone()),
            (false, Direction::Out) => hops.extend(lt.path.iter().cloned()),
            (false, Direction::In) => hops.extend(super::composed::reversed(&lt.path)),
        }
    }
    Ok(hops)
}

/// A composed link (D1451): the object reaches, from either end, through objects the reader
/// sees (`live`), an object of the other end (`eq`, `ne`, `in` its ids, `exists`, `missing`).
#[allow(clippy::too_many_arguments)]
pub(super) fn composed_filter(
    sql: &mut Sql,
    s: &super::OrgSchema,
    lt: &pnex_core::ontology::LinkTypeDef,
    f: &pnex_core::ontology::api::PropertyFilter,
    i: usize,
    org: &str,
    source: &str,
    live: &str,
    edge: &dyn Fn(&str) -> String,
) -> Result<String> {
    let end = match f.op {
        FilterOp::Exists | FilterOp::Missing => None,
        FilterOp::Eq | FilterOp::Ne | FilterOp::In => {
            let values = match f.op {
                FilterOp::In => f.value.as_array().cloned().unwrap_or_default(),
                _ => vec![f.value.clone()],
            };
            let ids = values
                .iter()
                .map(|v| {
                    v.as_str()
                        .and_then(|v| uuid::Uuid::parse_str(v.trim()).ok())
                })
                .collect::<Option<Vec<_>>>()
                .filter(|ids| !ids.is_empty() && ids.len() <= 500)
                .ok_or_else(|| {
                    invalid(
                        format!("filters.{i}.value"),
                        pnex_core::err_codes::FIELD_INVALID_UUID,
                    )
                })?;
            Some(sql.bind(ids))
        }
        _ => return Err(invalid(format!("filters.{i}.op"), FIELD_INVALID)),
    };
    let implements = |t: &str, k: &str| s.implements(t, k);
    let mut types_of = |set: &pnex_core::ontology::TypeSet| {
        let keys: Vec<String> = s
            .types
            .iter()
            .map(|(t, _, _)| t.key.clone())
            .filter(|t| set.admits(t, &implements))
            .collect();
        sql.bind(keys)
    };
    let ends = [
        (
            types_of(&lt.from_types),
            types_of(&lt.to_types),
            lt.path.clone(),
        ),
        (
            types_of(&lt.to_types),
            types_of(&lt.from_types),
            super::composed::reversed(&lt.path),
        ),
    ];
    let mut either = Vec::new();
    for (here, there, path) in ends {
        let mut cond = match &end {
            Some(ids) => format!("o.type_key = ANY({there}) AND o.id = ANY({ids})"),
            None => format!("o.type_key = ANY({there})"),
        };
        // Built from the far end: each level is one hop, `o` the object it reached.
        for (n, hop) in path.iter().enumerate().rev() {
            let Some(hl) = s.link_type(&hop.link_type) else {
                return Err(invalid(format!("filters.{i}.key"), FIELD_INVALID));
            };
            let e = format!("ce{n}");
            let (near, far) = match hop.direction {
                Direction::Out => ("source_object_id", "target_object_id"),
                Direction::In => ("target_object_id", "source_object_id"),
            };
            let (here_end, there_end) = match hl.symmetric {
                true => (
                    format!("o.id IN ({e}.{near}, {e}.{far})"),
                    format!("CASE WHEN {e}.{near} = o.id THEN {e}.{far} ELSE {e}.{near} END"),
                ),
                false => (format!("{e}.{near} = o.id"), format!("{e}.{far}")),
            };
            let rel = sql.bind(hop.link_type.clone());
            cond = format!(
                "EXISTS (SELECT 1 FROM resource_edges {e} WHERE {e}.org_id = {org} \
                 AND {e}.relation = {rel} AND {} AND {here_end} AND EXISTS (SELECT 1 FROM {source} o \
                 WHERE o.id = {there_end} AND o.org_id = {org} AND {live} AND {cond}))",
                edge(&e)
            );
        }
        either.push(format!("(o.type_key = ANY({here}) AND {cond})"));
    }
    let reached = format!("({})", either.join(" OR "));
    Ok(match f.op {
        FilterOp::Ne | FilterOp::Missing => format!("NOT {reached}"),
        _ => reached,
    })
}

/// `@external:<system>` (D369): the object's identity in that system,
/// matched in its own org only.
fn external_filter(
    sql: &mut Sql,
    f: &pnex_core::ontology::api::PropertyFilter,
    system: &str,
    field: &dyn Fn(&str) -> String,
) -> Result<String> {
    let text = |v: &Value| match v {
        Value::String(s) => pnex_core::ontology::external::external_id_of(s),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    };
    let sys = sql.bind(system.to_string());
    let id = match f.op {
        FilterOp::Exists | FilterOp::Missing => String::new(),
        FilterOp::Eq => {
            let v = text(&f.value).ok_or_else(|| invalid(field("value"), FIELD_INVALID))?;
            format!(" AND x.external_id = {}", sql.bind(v))
        }
        FilterOp::In => {
            let values: Option<Vec<String>> = f
                .value
                .as_array()
                .filter(|a| a.len() <= 500)
                .and_then(|a| a.iter().map(text).collect());
            let values = values.ok_or_else(|| invalid(field("value"), FIELD_INVALID))?;
            format!(" AND x.external_id = ANY({})", sql.bind(values))
        }
        _ => return Err(invalid(field("op"), FIELD_INVALID)),
    };
    let not = if f.op == FilterOp::Missing {
        "NOT "
    } else {
        ""
    };
    Ok(format!(
        "{not}EXISTS (SELECT 1 FROM external_ids x \
           WHERE x.object_id = o.id AND x.org_id = o.org_id AND x.system = {sys}{id})"
    ))
}

/// `hide` is what the caller may not read (D443): a hidden title or
/// property never matches a search or filter and never orders the rows,
/// so the result reveals nothing of it.
pub async fn run(
    db: &DatabaseConnection,
    client: Option<&crate::services::openobserve::client::Client>,
    org_id: i64,
    q: &OntologyQuery,
    hide: super::redact::Redaction,
) -> Result<QueryResult> {
    // Only the ontology query route reads a scenario, by `scenarios::query`.
    if q.scenario.is_some() {
        return Err(invalid("scenario", FIELD_INVALID));
    }
    run_on(db, Some(db), client, org_id, q, hide, true).await
}

/// [`run`] over any connection. `read_only` opens each timed read read-only: a read inside
/// a transaction that already wrote (a scenario, ontology-evolution.md D1448) cannot.
/// `series` reads the last values of `latest`; without it they are refused.
pub(super) async fn run_on<C: ConnectionTrait + TransactionTrait>(
    db: &C,
    series: Option<&DatabaseConnection>,
    client: Option<&crate::services::openobserve::client::Client>,
    org_id: i64,
    q: &OntologyQuery,
    hide: super::redact::Redaction,
    read_only: bool,
) -> Result<QueryResult> {
    let Plan {
        s,
        mut sql,
        with,
        last,
        source,
        title_hidden,
        ..
    } = plan(db, org_id, q, hide.clone()).await?;
    let limit = q.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, QUERY_LIMIT_MAX);
    let offset = q.offset.unwrap_or(0);
    let backend = sea_orm::DatabaseBackend::Postgres;

    let count_all = Statement::from_sql_and_values(
        backend,
        format!("WITH {with} SELECT count(*)::bigint AS n FROM {last}"),
        sql.params.clone(),
    );
    let every_id = Statement::from_sql_and_values(
        backend,
        format!("WITH {with} SELECT id FROM {last}"),
        sql.params.clone(),
    );
    let dir = if q.descending { "DESC" } else { "ASC" };
    // A hidden value sorts as absent (D443).
    let mut unless = |col: String, hidden: Vec<String>| {
        if hidden.is_empty() {
            col
        } else {
            let p = sql.bind(hidden);
            format!("(CASE WHEN type_key = ANY({p}) THEN NULL ELSE {col} END)")
        }
    };
    let title = unless("title".into(), title_hidden);
    let order = match q.order_by.as_deref().filter(|k| !k.is_empty()) {
        // The key enters the text: same charset check as the filters.
        // jsonb, not text: numbers sort as numbers (9 before 85), strings and ISO dates as text.
        Some(k) if valid_key(k) => {
            // A field of the interface (D1443): on each type, the property that fills it.
            let filled: Vec<(String, String)> = match q.interface.as_deref() {
                Some(i) if !i.is_empty() => s
                    .types
                    .iter()
                    .filter_map(|(t, _, _)| {
                        let prop = t.implements.get(i)?.get(k)?;
                        Some((t.key.clone(), prop.clone()))
                    })
                    .filter(|(_, prop)| valid_key(prop))
                    .collect(),
                _ => Vec::new(),
            };
            let col = match filled.is_empty() {
                true => unless(
                    format!("(properties -> '{k}')"),
                    hide.property_hidden_types(&s, k),
                ),
                false => {
                    let mut arms = String::new();
                    for (t, prop) in filled {
                        let shown = !hide.property_hidden_types(&s, &prop).contains(&t);
                        if shown {
                            let p = sql.bind(t);
                            arms.push_str(&format!(" WHEN {p} THEN properties -> '{prop}'"));
                        }
                    }
                    match arms.is_empty() {
                        true => "NULL::jsonb".to_string(),
                        false => format!("(CASE type_key{arms} END)"),
                    }
                }
            };
            format!("{col} {dir} NULLS LAST, {title}, id")
        }
        Some(_) => return Err(invalid("order_by", FIELD_INVALID)),
        None => format!("{title} {dir}, id"),
    };
    let lim = sql.bind(limit as i64);
    let off = sql.bind(offset as i64);
    // A traversal costs more than its page: walk it once for the page and the
    // count, on ids, then read the whole rows of the page only. A plain
    // selection counts and pages faster apart, each from an index.
    let traversed = !q.traverse.is_empty() || q.resolve_identity || q.object_set.is_some();
    let page = if traversed {
        format!(
            "WITH {with}, page AS MATERIALIZED (\
               SELECT id AS page_id, count(*) OVER () AS total FROM {last} \
               ORDER BY {order} LIMIT {lim} OFFSET {off}) \
             SELECT o.*, total FROM page JOIN {source} o ON o.id = page_id ORDER BY {order}"
        )
    } else {
        format!("WITH {with} SELECT * FROM {last} ORDER BY {order} LIMIT {lim} OFFSET {off}")
    };
    let page = Statement::from_sql_and_values(backend, page, sql.params);
    // What a set costs is its author's choice, not the reader's.
    let found = match q.resolve_identity || q.object_set.is_some() {
        true => rows_in(db, page, read_only).await?,
        false => db.query_all_raw(page).await?,
    };
    let count = match found.first() {
        Some(r) if traversed => r.try_get("", "total")?,
        None if traversed && offset == 0 => 0,
        // A page past the end has no row to carry the total.
        _ if q.object_set.is_some() => match rows_in(db, count_all, read_only).await?.first() {
            Some(r) => r.try_get("", "n")?,
            None => 0,
        },
        _ => match db.query_one_raw(count_all).await? {
            Some(r) => r.try_get("", "n")?,
            None => 0,
        },
    };
    let rows = found
        .iter()
        .map(|r| objects::Model::from_query_result(r, ""))
        .collect::<std::result::Result<Vec<_>, _>>()?;

    let mut ids = if q.with_external_ids {
        let ids: Vec<uuid::Uuid> = rows.iter().map(|o| o.id).collect();
        super::external_ids::of_objects(db, org_id, &ids).await?
    } else {
        Default::default()
    };
    let mut out: Vec<QueryRow> = rows
        .iter()
        .map(|o| QueryRow {
            object: view(o, &s),
            latest: Default::default(),
            external_ids: ids.remove(&o.id).unwrap_or_default(),
            links: Default::default(),
            links_truncated: false,
            identity: None,
        })
        .collect();
    // The last telemetry value is the present's: never joined to a read
    // as of a past instant (D900).
    if !q.latest.is_empty() && q.as_of.is_none() {
        let series = series.ok_or_else(|| invalid("latest", FIELD_INVALID))?;
        super::series::join_latest(series, client, org_id, &s, &q.latest, &mut out).await?;
    }
    let as_of = parse_instant("as_of", q.as_of.as_deref())?;
    let valid_at = parse_instant("valid_at", q.valid_at.as_deref())?;
    let mut entities = None;
    if q.resolve_identity {
        let page: Vec<uuid::Uuid> = rows.iter().map(|o| o.id).collect();
        // The whole selection, to count its entities, when the page does not hold it all.
        let ids = match count as usize == page.len() || count > ENTITIES_MAX {
            true => page,
            false => rows_in(db, every_id, read_only)
                .await?
                .iter()
                .map(|r| r.try_get("", "id"))
                .collect::<std::result::Result<_, _>>()?,
        };
        let hidden = |id: &str| hide.hides_object(id);
        let keys = super::identity::keys(db, org_id, &ids, as_of, valid_at, hidden).await?;
        entities = (count <= ENTITIES_MAX).then(|| {
            let alone = ids.iter().filter(|id| !keys.contains_key(id)).count();
            let groups: std::collections::HashSet<_> =
                ids.iter().filter_map(|id| keys.get(id)).collect();
            (alone + groups.len()) as i64
        });
        for (row, o) in out.iter_mut().zip(&rows) {
            row.identity = keys.get(&o.id).cloned();
        }
    }
    if !q.with_links.is_empty() {
        let ids: Vec<uuid::Uuid> = rows.iter().map(|o| o.id).collect();
        let mut links =
            super::links::of_rows(db, org_id, &q.with_links, &ids, as_of, valid_at).await?;
        for (row, o) in out.iter_mut().zip(&rows) {
            row.links = links.remove(&o.id).unwrap_or_default();
            row.links_truncated = row.links.len() > LINKS_PER_ROW_MAX;
            row.links.truncate(LINKS_PER_ROW_MAX);
        }
    }
    // Derived values asked for the page, one statement each (D1444).
    if let (false, Some(t)) = (q.derived.is_empty(), q.type_key.as_deref()) {
        let ids: Vec<uuid::Uuid> = rows.iter().map(|o| o.id).collect();
        let mut values =
            super::derived::values(db, org_id, &s, t, &q.derived, &ids, as_of, &hide).await?;
        for row in out.iter_mut() {
            row.object.derived = values.remove(&row.object.id).unwrap_or_default();
        }
    }
    if let Some(at) = as_of {
        let ids: Vec<uuid::Uuid> = rows.iter().map(|o| o.id).collect();
        let flags = super::objects::properties_as_of(db, &ids, at).await?;
        for (row, o) in out.iter_mut().zip(&rows) {
            row.object.properties_as_of = flags.get(&o.id).map(|f| f.to_string());
        }
    }
    Ok(QueryResult {
        count,
        entities,
        rows: out,
    })
}

/// Ids of every object a query selects, sorted, at most `max` + 1; its page is ignored.
pub(super) async fn every_id(
    db: &DatabaseConnection,
    org_id: i64,
    q: &OntologyQuery,
    hide: super::redact::Redaction,
    max: usize,
) -> Result<Vec<uuid::Uuid>> {
    let Plan {
        sql, with, last, ..
    } = plan(db, org_id, q, hide).await?;
    let text = format!(
        "WITH {with} SELECT DISTINCT id FROM {last} ORDER BY id LIMIT {}",
        max + 1
    );
    let postgres = sea_orm::DatabaseBackend::Postgres;
    let rows = rows_timed(
        db,
        Statement::from_sql_and_values(postgres, text, sql.params),
    )
    .await?;
    let ids = rows.iter().map(|r| r.try_get("", "id"));
    Ok(ids.collect::<std::result::Result<_, _>>()?)
}

/// Rows of a statement whose cost the caller chooses: it cannot hold a connection for long.
pub(super) async fn rows_timed(
    db: &DatabaseConnection,
    statement: Statement,
) -> Result<Vec<sea_orm::QueryResult>> {
    rows_in(db, statement, true).await
}

async fn rows_in<C: ConnectionTrait + TransactionTrait>(
    db: &C,
    statement: Statement,
    read_only: bool,
) -> Result<Vec<sea_orm::QueryResult>> {
    use sea_orm::TransactionSession;
    let txn = db.begin().await?;
    let only = if read_only {
        "SET TRANSACTION READ ONLY; "
    } else {
        ""
    };
    txn.execute_unprepared(&format!("{only}SET LOCAL statement_timeout = {TIMEOUT_MS}"))
        .await?;
    let rows = txn.query_all_raw(statement).await.map_err(|e| {
        match e.to_string().contains("statement timeout") {
            true => super::OntologyError::AggregateTimeout,
            false => super::OntologyError::Db(e),
        }
    })?;
    txn.commit().await?;
    Ok(rows)
}

/// The selection of a query as CTEs, shared by its rows and its aggregates:
/// same filters, same validity, same masking of what filters may match.
pub(super) struct Plan {
    pub(super) s: super::OrgSchema,
    pub(super) sql: Sql,
    pub(super) with: String,
    /// The CTE holding the selected objects.
    pub(super) last: String,
    /// What the CTEs read objects from: the table, or its replay at `as_of`.
    source: String,
    /// Placeholder of the query's instant.
    pub(super) at: String,
    title_hidden: Vec<String>,
}

pub(super) async fn plan<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    q: &OntologyQuery,
    hide: super::redact::Redaction,
) -> Result<Plan> {
    let Some(key) = q.object_set.as_deref().filter(|k| !k.is_empty()) else {
        return plan_over(db, org_id, q, hide, None).await;
    };
    let mut set = super::object_sets::query_of(db, org_id, key)
        .await?
        .ok_or_else(|| invalid("object_set", FIELD_INVALID))?;
    // Refused at its save: a set that names another could name itself.
    set.object_set = None;
    // The reader's instant wins over the one kept in the set.
    if q.as_of.is_some() {
        (set.as_of, set.valid_at) = (q.as_of.clone(), q.valid_at.clone());
    }
    let picked = plan_over(db, org_id, &set, hide.clone(), None)
        .await
        .map_err(|e| match e {
            // A type or a property it names is gone: its own fields mean nothing to the reader.
            super::OntologyError::Invalid { .. } => invalid("object_set", FIELD_INVALID),
            other => other,
        })?;
    plan_over(db, org_id, q, hide, Some(picked)).await
}

/// `within_set`: the plan of the set the objects must belong to.
async fn plan_over<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    q: &OntologyQuery,
    hide: super::redact::Redaction,
    within_set: Option<Plan>,
) -> Result<Plan> {
    let s = schema(db, org_id).await?;
    let hops = traversal(&s, &q.traverse)?;
    if hops.len() > MAX_HOPS {
        return Err(invalid(
            "traverse",
            format!("{}:{MAX_HOPS}", pnex_core::err_codes::FIELD_MAX_LENGTH),
        ));
    }
    if q.with_links.len() > WITH_LINKS_MAX {
        return Err(invalid(
            "with_links",
            format!(
                "{}:{WITH_LINKS_MAX}",
                pnex_core::err_codes::FIELD_MAX_LENGTH
            ),
        ));
    }
    for (i, k) in q.with_links.iter().enumerate() {
        if s.link_type(k).is_none() {
            return Err(invalid(format!("with_links.{i}"), FIELD_INVALID));
        }
    }
    let mut ctes = Vec::new();
    // The placeholders of the set come first, its own steps stay inside its CTE.
    let mut sql = match within_set {
        None => Sql { params: Vec::new() },
        Some(p) => {
            ctes.push(format!(
                "picked AS MATERIALIZED (WITH {} SELECT DISTINCT id FROM {})",
                p.with, p.last
            ));
            p.sql
        }
    };
    let org = sql.bind(org_id);
    let at_ts: DateTimeWithTimeZone =
        parse_instant("as_of", q.as_of.as_deref())?.unwrap_or_else(|| chrono::Utc::now().into());
    let at = sql.bind(at_ts);
    let valid = match parse_instant("valid_at", q.valid_at.as_deref())? {
        Some(t) => sql.bind(t),
        None => at.clone(),
    };
    let archived = q.include_archived && q.as_of.is_none();
    let live = seen(&mut sql, &hide, &at, archived, q.as_of.is_some());
    let mut start = vec![format!("o.org_id = {org}"), live.clone()];
    if q.skip_erased {
        start.push("o.erased_at IS NULL".into());
    }
    if !ctes.is_empty() {
        start.push("o.id = ANY(ARRAY(SELECT id FROM picked))".into());
    }
    // `cond` on the types where the caller sees the value, false elsewhere.
    let visible = |sql: &mut Sql, cond: String, hidden: Vec<String>| {
        if hidden.is_empty() {
            cond
        } else {
            let p = sql.bind(hidden);
            format!("(({cond}) AND NOT (o.type_key = ANY({p})))")
        }
    };
    let title_hidden = hide.title_hidden_types(&s);

    if let Some(t) = q.type_key.as_deref().filter(|t| !t.is_empty()) {
        if !s.knows(t) {
            return Err(invalid("type_key", FIELD_INVALID));
        }
        let p = sql.bind(t.to_string());
        start.push(format!("o.type_key = {p}"));
    }
    // An interface (D1443): the types that implement it, and the property each fills a field with.
    let mapped: Vec<(&str, &std::collections::BTreeMap<String, String>)> =
        match q.interface.as_deref().filter(|i| !i.is_empty()) {
            Some(i) => {
                let m: Vec<_> = s
                    .types
                    .iter()
                    .filter_map(|(t, _, _)| t.implements.get(i).map(|f| (t.key.as_str(), f)))
                    .collect();
                if m.is_empty() {
                    return Err(invalid("interface", FIELD_INVALID));
                }
                let p = sql.bind(m.iter().map(|(k, _)| k.to_string()).collect::<Vec<_>>());
                start.push(format!("o.type_key = ANY({p})"));
                m
            }
            None => Vec::new(),
        };
    if !q.ids.is_empty() {
        let ids: Vec<uuid::Uuid> = q
            .ids
            .iter()
            .map(|i| {
                uuid::Uuid::parse_str(i)
                    .map_err(|_| invalid("ids", pnex_core::err_codes::FIELD_INVALID_UUID))
            })
            .collect::<Result<_>>()?;
        let p = sql.bind(ids);
        start.push(format!("o.id = ANY({p})"));
    }
    // What the object must say, apart from what it is: the other records may say it too.
    let mut wanted = Vec::new();
    if let Some(text) = q.text.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
        // « elodie » finds « Élodie » (crm.md D447).
        let pat = pnex_core::fold::escape_like(&pnex_core::fold::fold(text));
        let p = sql.bind(format!("%{pat}%"));
        let cond = format!("{} LIKE {p}", pnex_core::fold::sql("o.title"));
        wanted.push(visible(&mut sql, cond, title_hidden.clone()));
    }
    // On one type, filter values take the stored form of their property.
    let mut filters = q.filters.clone();
    if let Some(t) = q.type_key.as_deref().and_then(|t| s.object_type(t)) {
        pnex_core::ontology::schema::normalize_filters(&t.properties, &mut filters);
    }
    // A filter key naming a link type (not a property of the queried type)
    // matches the objects linked to the value, never a property that cannot exist.
    let typed = q.type_key.as_deref().and_then(|t| s.object_type(t));
    let is_link = |k: &str| {
        s.link_type(k).is_some() && !typed.is_some_and(|t| t.properties.iter().any(|p| p.key == k))
    };
    let link_valid = match q.as_of.is_some() {
        true => known_link("le", &at, &valid),
        false => validity("le", &valid, false),
    };
    let all_props: Vec<_> = s.types.iter().flat_map(|(t, _, _)| &t.properties).collect();
    // A composed link (D1451) walks objects and links as the rest of the query reads them.
    let composed_source = match q.as_of.is_some() {
        true => objects_as_of(&at, &known_at_key(&s)),
        false => "objects".to_string(),
    };
    let composed_edge = |e: &str| match q.as_of.is_some() {
        true => known_link(e, &at, &valid),
        false => validity(e, &valid, false),
    };
    for (i, f) in filters.iter_mut().enumerate() {
        // A field of the interface: on each type, the filter on the property that fills it.
        if mapped.iter().any(|(_, m)| m.contains_key(&f.key)) {
            let mut any = Vec::new();
            for (t, m) in &mapped {
                let (Some(prop), Some(def)) = (m.get(&f.key), s.object_type(t)) else {
                    continue;
                };
                let mut one = vec![pnex_core::ontology::api::PropertyFilter {
                    key: prop.clone(),
                    ..f.clone()
                }];
                pnex_core::ontology::schema::normalize_filters(&def.properties, &mut one);
                let g = &mut one[0];
                money_filter(def.properties.iter(), g)
                    .and_then(|_| list_filter(def.properties.iter(), g))
                    .map_err(|(part, token)| invalid(format!("filters.{i}.{part}"), token))?;
                let tk = sql.bind(t.to_string());
                let cond = filter_sql(&mut sql, g, i)?;
                let hidden = hide.property_hidden_types(&s, &g.key);
                any.push(visible(
                    &mut sql,
                    format!("(o.type_key = {tk} AND {cond})"),
                    hidden,
                ));
            }
            wanted.push(format!("({})", any.join(" OR ")));
            continue;
        }
        match typed {
            Some(t) => money_filter(t.properties.iter(), f)
                .and_then(|_| list_filter(t.properties.iter(), f)),
            None => money_filter(all_props.iter().copied(), f)
                .and_then(|_| list_filter(all_props.iter().copied(), f)),
        }
        .map_err(|(part, token)| invalid(format!("filters.{i}.{part}"), token))?;
        let composed = s
            .link_type(&f.key)
            .filter(|l| !l.path.is_empty() && is_link(&f.key));
        let cond = match (composed, is_link(&f.key)) {
            (Some(lt), _) => composed_filter(
                &mut sql,
                &s,
                lt,
                f,
                i,
                &org,
                &composed_source,
                &live,
                &composed_edge,
            )?,
            (None, true) => link_filter(&mut sql, f, i, &org, &link_valid)?,
            (None, false) => filter_sql(&mut sql, f, i)?,
        };
        let hidden = hide.property_hidden_types(&s, &f.key);
        wanted.push(visible(&mut sql, cond, hidden));
    }
    if let Some(raw) = q.label.as_deref().filter(|l| !l.trim().is_empty()) {
        let (filter, _) = pnex_core::resources::parse_label_filter(raw);
        let filter = filter.ok_or_else(|| invalid("label", FIELD_INVALID))?;
        let kind = q
            .type_key
            .as_deref()
            .and_then(|t| s.object_type(t))
            .map(|d| d.label_kind());
        let hits = crate::services::resources::labels::ids_with_label(
            db,
            org_id,
            &filter,
            kind.as_deref(),
        )
        .await?;
        // A labels kind names the object's type (`object:<type>` or a native key).
        let prefix = pnex_core::ontology::OBJECT_LABEL_PREFIX;
        let kinds = sql.bind(
            hits.iter()
                .map(|(k, _)| k.strip_prefix(prefix).unwrap_or(k).to_string())
                .collect::<Vec<_>>(),
        );
        let ids = sql.bind(hits.into_iter().map(|(_, i)| i).collect::<Vec<_>>());
        start.push(format!(
            "(o.type_key, o.native_id) IN (SELECT * FROM unnest({kinds}::text[], {ids}::text[]))"
        ));
    }
    if let Some(within) = q.within.as_deref().filter(|w| !w.is_empty()) {
        let id = uuid::Uuid::parse_str(within)
            .map_err(|_| invalid("within", pnex_core::err_codes::FIELD_INVALID_UUID))?;
        let root = super::objects::find(db, org_id, id).await?;
        let rk = sql.bind(root.type_key);
        let ri = sql.bind(root.native_id);
        start.push(format!(
            "(o.type_key, o.native_id) IN (\
               WITH RECURSIVE sub(kind, id, depth) AS (\
                 SELECT child_kind, child_id, 1 FROM resource_containments \
                   WHERE org_id = {org} AND parent_kind = {rk} AND parent_id = {ri} \
                 UNION ALL \
                 SELECT c.child_kind, c.child_id, sub.depth + 1 FROM resource_containments c \
                   JOIN sub ON c.parent_kind = sub.kind AND c.parent_id = sub.id \
                   WHERE c.org_id = {org} AND sub.depth < 32) \
               SELECT kind, id FROM sub)"
        ));
    }

    // Without `as_of` the table itself: the replay costs a lateral join.
    let source = if q.as_of.is_some() {
        objects_as_of(&at, &known_at_key(&s))
    } else {
        "objects".to_string()
    };
    let ev = match q.as_of.is_some() {
        true => known_link("e", &at, &valid),
        false => validity("e", &valid, false),
    };
    // With several filters, each may be met by another record of the entity (D1404): the
    // entities that meet every one of them are in all these sets.
    let whole = q.resolve_identity && wanted.len() > 1;
    if whole && wanted.len() > WHOLE_MAX {
        return Err(invalid(
            "filters",
            format!("{}:{WHOLE_MAX}", pnex_core::err_codes::FIELD_MAX_LENGTH),
        ));
    }
    if whole {
        let sets: Vec<String> = wanted
            .drain(..)
            .enumerate()
            .map(|(i, cond)| {
                let (m, g) = (format!("w{i}"), format!("v{i}"));
                let base = start.join(" AND ");
                ctes.push(format!(
                    "{m} AS (SELECT o.id FROM {source} o WHERE {base} AND {cond})"
                ));
                ctes.push(super::identity::closure(&g, &m, &org, &ev));
                format!("SELECT id FROM {g}")
            })
            .collect();
        start.push(format!("o.id = ANY(ARRAY({}))", sets.join(" INTERSECT ")));
    }
    start.append(&mut wanted);
    // Step `n`: the objects matching `cond`, with the other records of each when asked (D1404).
    // `ANY(ARRAY(..))`, not `IN`: the planner guesses a recursive CTE far too large and would
    // read the whole table for a handful of records (630 ms against 3 ms on 100k objects).
    let step = |n: usize, cond: String| match q.resolve_identity {
        false => vec![format!("h{n} AS (SELECT o.* FROM {source} o WHERE {cond})")],
        true => vec![
            format!("m{n} AS (SELECT o.id FROM {source} o WHERE {cond})"),
            super::identity::closure(&format!("g{n}"), &format!("m{n}"), &org, &ev),
            format!(
                "h{n} AS (SELECT o.* FROM {source} o WHERE o.id = ANY(ARRAY(SELECT id FROM g{n})) \
                   AND {live}{})",
                if q.skip_erased {
                    " AND o.erased_at IS NULL"
                } else {
                    ""
                },
            ),
        ],
    };
    ctes.extend(step(0, start.join(" AND ")));
    // Conditions on the objects the last hop reaches, same masking as `filters`.
    let mut reached = String::new();
    for (i, f) in q.reached.clone().iter_mut().enumerate() {
        money_filter(all_props.iter().copied(), f)
            .and_then(|_| list_filter(all_props.iter().copied(), f))
            .map_err(|(part, token)| invalid(format!("reached.{i}.{part}"), token))?;
        let composed = s
            .link_type(&f.key)
            .filter(|l| !l.path.is_empty() && is_link(&f.key));
        let cond = match (composed, is_link(&f.key)) {
            (Some(lt), _) => composed_filter(
                &mut sql,
                &s,
                lt,
                f,
                i,
                &org,
                &composed_source,
                &live,
                &composed_edge,
            )?,
            (None, true) => link_filter(&mut sql, f, i, &org, &link_valid)?,
            (None, false) => filter_sql(&mut sql, f, i)?,
        };
        let hidden = hide.property_hidden_types(&s, &f.key);
        reached.push_str(" AND ");
        reached.push_str(&visible(&mut sql, cond, hidden));
    }
    for (i, hop) in hops.iter().enumerate() {
        let Some(lt) = s.link_type(&hop.link_type) else {
            return Err(invalid("traverse", FIELD_INVALID));
        };
        let rel = sql.bind(hop.link_type.clone());
        let (from, to) = match hop.direction {
            Direction::Out => ("source_object_id", "target_object_id"),
            Direction::In => ("target_object_id", "source_object_id"),
        };
        let walk = |from: &str, to: &str| {
            format!(
                "SELECT e.{to} FROM h{i} h JOIN resource_edges e ON e.{from} = h.id \
                   AND e.org_id = {org} AND e.relation = {rel} AND {ev}"
            )
        };
        let mut reach = walk(from, to);
        if lt.symmetric {
            reach = format!("{reach} UNION ALL {}", walk(to, from));
        }
        // `IN`, not a join with `DISTINCT`: an object reached twice is one row
        // without comparing whole rows, their jsonb included.
        let last = if i + 1 == hops.len() {
            reached.as_str()
        } else {
            ""
        };
        ctes.extend(step(i + 1, format!("o.id IN ({reach}) AND {live}{last}")));
    }
    Ok(Plan {
        s,
        sql,
        with: match q.resolve_identity {
            true => format!("RECURSIVE {}", ctes.join(", ")),
            false => ctes.join(", "),
        },
        last: format!("h{}", hops.len()),
        source,
        at,
        title_hidden,
    })
}
