//! Typed temporal links (D179) over `resource_edges`: open, close (never
//! delete), read "as of" an instant. Cardinality and attributes come from
//! the link type; `measures` additionally binds a device metric to a
//! `series` property of the target (D181).

use std::collections::{HashMap, HashSet};

use pnex_core::err_codes::{FIELD_INVALID, FIELD_REQUIRED};
use pnex_core::ontology::api::{LinkInput, LinkView, ObjectRef};
use pnex_core::ontology::schema::check_values;
use pnex_core::ontology::{
    is_identity_link, PropertyKind, DEPICTS_MAIN, DEPICTS_POSE, DEPICTS_ROLE, MAIN_ROLES,
    MEASURES_METRIC, MEASURES_PROPERTY, REL_DEPICTS, REL_DIFFERENT_FROM, REL_MEASURES, REL_SAME_AS,
};
use sea_orm::prelude::DateTimeWithTimeZone;
use sea_orm::sea_query::{Expr, OnConflict};
use sea_orm::{
    ColumnTrait, Condition, ConnectionTrait, DatabaseConnection, DbErr, EntityTrait,
    FromQueryResult, QueryFilter, QueryOrder, Set,
};
use serde_json::{Map, Value};
use uuid::Uuid;

use super::changes::{self, Change};
use super::objects::find;
use super::{parse_instant, role_allows, schema, Actor, OntologyError, OrgSchema, Result};
use crate::models::_entities::{objects, resource_edges};

pub fn object_ref(o: &objects::Model) -> ObjectRef {
    ObjectRef {
        id: o.id.to_string(),
        type_key: o.type_key.clone(),
        title: o.title.clone(),
        native_id: o.native_id.clone(),
    }
}

/// Identities of a batch of ids, one query.
pub async fn refs<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    ids: impl IntoIterator<Item = Uuid>,
) -> std::result::Result<HashMap<Uuid, objects::Model>, sea_orm::DbErr> {
    let ids: Vec<Uuid> = ids.into_iter().collect();
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    Ok(objects::Entity::find()
        .filter(objects::Column::OrgId.eq(org_id))
        .filter(objects::Column::Id.is_in(ids))
        .all(db)
        .await?
        .into_iter()
        .map(|o| (o.id, o))
        .collect())
}

/// `refs` with each title and property document as recorded at `at`
/// (D900): an object of a pack without history keeps its current state
/// (reference objects, markets-research.md §3.12).
pub async fn refs_at<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    ids: impl IntoIterator<Item = Uuid>,
    at: Option<DateTimeWithTimeZone>,
) -> std::result::Result<HashMap<Uuid, objects::Model>, sea_orm::DbErr> {
    let mut rows = refs(db, org_id, ids).await?;
    let Some(at) = at.filter(|_| !rows.is_empty()) else {
        return Ok(rows);
    };
    let ids: Vec<Uuid> = rows.keys().copied().collect();
    let versions = db
        .query_all_raw(sea_orm::Statement::from_sql_and_values(
            sea_orm::DatabaseBackend::Postgres,
            "SELECT DISTINCT ON (object_id) object_id, title, properties FROM object_versions \
             WHERE object_id = ANY($1) AND at <= $2 ORDER BY object_id, at DESC",
            vec![ids.into(), at.into()],
        ))
        .await?;
    for v in versions {
        let id: Uuid = v.try_get("", "object_id")?;
        if let Some(o) = rows.get_mut(&id) {
            o.title = v.try_get("", "title")?;
            o.properties = v.try_get("", "properties")?;
        }
    }
    Ok(rows)
}

fn end_ref(
    id: Option<Uuid>,
    kind: &str,
    native: &str,
    by_id: &HashMap<Uuid, objects::Model>,
) -> ObjectRef {
    match id.and_then(|id| by_id.get(&id)) {
        Some(o) => object_ref(o),
        None => ObjectRef {
            id: id.map(|i| i.to_string()).unwrap_or_default(),
            type_key: kind.into(),
            title: String::new(),
            native_id: native.into(),
        },
    }
}

pub async fn views<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    edges: &[resource_edges::Model],
) -> std::result::Result<Vec<LinkView>, sea_orm::DbErr> {
    let ids: Vec<Uuid> = edges
        .iter()
        .flat_map(|e| [e.source_object_id, e.target_object_id])
        .flatten()
        .collect();
    let by_id = refs(db, org_id, ids).await?;
    Ok(views_from(edges, &by_id))
}

/// A link as the journal keeps it: its revision is for the next write only.
pub fn document(mut link: LinkView) -> Value {
    link.revision.clear();
    serde_json::to_value(link).unwrap_or_default()
}

/// `views` with the ends already loaded.
fn views_from(
    edges: &[resource_edges::Model],
    by_id: &HashMap<Uuid, objects::Model>,
) -> Vec<LinkView> {
    edges
        .iter()
        .map(|e| LinkView {
            // The date, not the attributes: some may be hidden from the reader.
            revision: crate::services::item_revision::of(&e.updated_at),
            id: e.id,
            link_type: e.relation.clone(),
            source: end_ref(e.source_object_id, &e.source_kind, &e.source_id, by_id),
            target: end_ref(e.target_object_id, &e.target_kind, &e.target_id, by_id),
            attributes: e.attributes.as_object().cloned().unwrap_or_default(),
            valid_from: e.valid_from.to_rfc3339(),
            valid_to: e.valid_to.map(|t| t.to_rfc3339()),
            source_ref: e.source_ref.clone(),
            history: None,
            composed: false,
        })
        .collect()
}

/// Validity at `t`: started at or before `t`, not closed at `t`.
pub fn valid_at(t: DateTimeWithTimeZone) -> Condition {
    Condition::all()
        .add(resource_edges::Column::ValidFrom.lte(t))
        .add(
            Condition::any()
                .add(resource_edges::Column::ValidTo.is_null())
                .add(resource_edges::Column::ValidTo.gt(t)),
        )
}

/// Links as known at `as_of` (markets-research.md D913), valid at
/// `valid_at`: their last recorded state at `as_of` decides, not today's
/// row. A link recorded after `as_of` does not exist then, whatever its
/// `valid_from`; a closing recorded later is not seen.
pub fn known_at(as_of: DateTimeWithTimeZone, valid_at: DateTimeWithTimeZone) -> Condition {
    Condition::all().add(Expr::cust_with_values(
        "(SELECT v.valid_from <= $2 AND (v.valid_to IS NULL OR v.valid_to > $2) AND NOT v.erased \
          FROM link_versions v WHERE v.edge_id = resource_edges.id AND v.at <= $1 \
          ORDER BY v.at DESC LIMIT 1) IS TRUE",
        [as_of, valid_at],
    ))
}

/// The links read at `as_of` with their recorded validity, attributes and
/// provenance at that instant instead of today's, flagged `partial` when
/// that state was taken over at the migration (Q-BT1).
pub async fn as_known<C: ConnectionTrait>(
    db: &C,
    edges: Vec<resource_edges::Model>,
    as_of: DateTimeWithTimeZone,
) -> std::result::Result<(Vec<resource_edges::Model>, HashSet<i64>), sea_orm::DbErr> {
    if edges.is_empty() {
        return Ok((edges, HashSet::new()));
    }
    let ids: Vec<i64> = edges.iter().map(|e| e.id).collect();
    let rows = db
        .query_all_raw(sea_orm::Statement::from_sql_and_values(
            sea_orm::DatabaseBackend::Postgres,
            "SELECT DISTINCT ON (edge_id) edge_id, valid_from, valid_to, attributes, source_ref, partial \
             FROM link_versions WHERE edge_id = ANY($1) AND at <= $2 ORDER BY edge_id, at DESC",
            vec![ids.into(), as_of.into()],
        ))
        .await?;
    let mut known = HashMap::new();
    for r in rows {
        let id: i64 = r.try_get("", "edge_id")?;
        known.insert(
            id,
            (
                r.try_get::<DateTimeWithTimeZone>("", "valid_from")?,
                r.try_get::<Option<DateTimeWithTimeZone>>("", "valid_to")?,
                r.try_get::<Value>("", "attributes")?,
                r.try_get::<Option<String>>("", "source_ref")?,
                r.try_get::<bool>("", "partial")?,
            ),
        );
    }
    let mut partial = HashSet::new();
    let edges = edges
        .into_iter()
        .filter_map(|mut e| {
            let (from, to, attributes, source_ref, part) = known.remove(&e.id)?;
            (e.valid_from, e.valid_to, e.attributes, e.source_ref) =
                (from, to, attributes, source_ref);
            if part {
                partial.insert(e.id);
            }
            Some(e)
        })
        .collect();
    Ok((edges, partial))
}

/// Links of an object (either end). `as_of` = links as known then (D913),
/// valid at `valid_at` (default `as_of`, D912); `valid_at` alone = valid
/// then as known today; `history` = every link ever, newest first (closed
/// ones included).
pub async fn for_object(
    db: &DatabaseConnection,
    org_id: i64,
    id: Uuid,
    as_of: Option<DateTimeWithTimeZone>,
    valid_at_t: Option<DateTimeWithTimeZone>,
    history: bool,
) -> Result<Vec<LinkView>> {
    find(db, org_id, id).await?;
    let mut q = resource_edges::Entity::find()
        .filter(resource_edges::Column::OrgId.eq(org_id))
        .filter(
            Condition::any()
                .add(resource_edges::Column::SourceObjectId.eq(id))
                .add(resource_edges::Column::TargetObjectId.eq(id)),
        )
        .order_by_desc(resource_edges::Column::ValidFrom);
    let Some(as_of) = as_of else {
        if !history {
            q = q.filter(valid_at(
                valid_at_t.unwrap_or_else(|| chrono::Utc::now().into()),
            ));
        }
        let rows = q.all(db).await?;
        return Ok(views(db, org_id, &rows).await?);
    };
    // The history as known at `as_of`: links recorded by then, in their state then.
    let cond = match history {
        true => Condition::all().add(Expr::cust_with_values(
            "EXISTS (SELECT 1 FROM link_versions v \
               WHERE v.edge_id = resource_edges.id AND v.at <= $1 AND NOT v.erased)",
            [as_of],
        )),
        false => known_at(as_of, valid_at_t.unwrap_or(as_of)),
    };
    let rows = q.filter(cond).all(db).await?;
    let (rows, partial) = as_known(db, rows, as_of).await?;
    let ids: Vec<Uuid> = rows
        .iter()
        .flat_map(|e| [e.source_object_id, e.target_object_id])
        .flatten()
        .collect();
    let by_id = refs_at(db, org_id, ids, Some(as_of)).await?;
    let mut out = views_from(&rows, &by_id);
    for v in &mut out {
        if partial.contains(&v.id) {
            v.history = Some("partial".into());
        }
    }
    Ok(out)
}

/// Links of the rows of a query of these types, by row, latest first, as
/// `for_object` dates them: one more than the cap when a row has more.
pub async fn of_rows<C: sea_orm::ConnectionTrait>(
    db: &C,
    org_id: i64,
    types: &[String],
    rows: &[Uuid],
    as_of: Option<DateTimeWithTimeZone>,
    valid_at: Option<DateTimeWithTimeZone>,
) -> Result<HashMap<Uuid, Vec<LinkView>>> {
    let valid = valid_at
        .or(as_of)
        .unwrap_or_else(|| chrono::Utc::now().into());
    let mut sql = super::query::Sql { params: Vec::new() };
    let (ids, org) = (sql.bind(rows.to_vec()), sql.bind(org_id));
    let (types, valid) = (sql.bind(types.to_vec()), sql.bind(valid));
    let cond = match as_of {
        Some(t) => super::query::known_link("e", &sql.bind(t), &valid),
        None => super::query::validity("e", &valid, false),
    };
    let found = db
        .query_all_raw(sea_orm::Statement::from_sql_and_values(
            sea_orm::DatabaseBackend::Postgres,
            format!(
                "SELECT r.id AS row_id, l.* FROM unnest({ids}::uuid[]) r(id) CROSS JOIN LATERAL (\
                   SELECT e.* FROM resource_edges e \
                   WHERE e.org_id = {org} AND e.relation = ANY({types}) \
                     AND (e.source_object_id = r.id OR e.target_object_id = r.id) AND {cond} \
                   ORDER BY e.valid_from DESC, e.id LIMIT {}) l",
                pnex_core::ontology::flow::LINKS_PER_ROW_MAX + 1
            ),
            sql.params,
        ))
        .await?;
    // A link between two rows is found once for each.
    let mut of: Vec<(Uuid, i64)> = Vec::with_capacity(found.len());
    let mut edges: HashMap<i64, resource_edges::Model> = HashMap::new();
    for r in &found {
        let e = resource_edges::Model::from_query_result(r, "")?;
        of.push((r.try_get("", "row_id")?, e.id));
        edges.insert(e.id, e);
    }
    let edges: Vec<_> = edges.into_values().collect();
    let (edges, partial) = match as_of {
        Some(t) => as_known(db, edges, t).await?,
        None => (edges, HashSet::new()),
    };
    let ends: Vec<Uuid> = edges
        .iter()
        .flat_map(|e| [e.source_object_id, e.target_object_id])
        .flatten()
        .collect();
    let by_id = refs_at(db, org_id, ends, as_of).await?;
    let links: HashMap<i64, LinkView> = views_from(&edges, &by_id)
        .into_iter()
        .map(|mut v| {
            v.history = partial.contains(&v.id).then(|| "partial".into());
            (v.id, v)
        })
        .collect();
    let mut out: HashMap<Uuid, Vec<LinkView>> = HashMap::new();
    for (row, id) in of {
        out.entry(row).or_default().extend(links.get(&id).cloned());
    }
    Ok(out)
}

async fn open_exists<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    relation: &str,
    cond: Condition,
) -> std::result::Result<bool, sea_orm::DbErr> {
    Ok(resource_edges::Entity::find()
        .filter(resource_edges::Column::OrgId.eq(org_id))
        .filter(resource_edges::Column::Relation.eq(relation))
        .filter(resource_edges::Column::ValidTo.is_null())
        .filter(cond)
        .one(db)
        .await?
        .is_some())
}

fn parse_id(field: &str, raw: &str) -> Result<Uuid> {
    Uuid::parse_str(raw.trim())
        .map_err(|_| super::invalid(field, pnex_core::err_codes::FIELD_INVALID_UUID))
}

/// Opens a link. Both ends must be live objects of the org, admitted by
/// the link type; the caller's role must allow writing both ends (D188).
/// Works inside a transaction (the journal entry is queued at once).
/// A blocked link type makes no new link; closing one stays possible (D1447).
fn retired(lt: &pnex_core::ontology::LinkTypeDef) -> Result<()> {
    if lt.lifecycle.blocked(chrono::Utc::now().date_naive()) {
        return Err(OntologyError::Retired {
            kind: "link_type",
            key: lt.key.clone(),
        });
    }
    Ok(())
}

pub async fn create<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    actor: &Actor,
    input: &LinkInput,
) -> Result<LinkView> {
    create_with(db, &schema(db, org_id).await?, org_id, actor, input).await
}

/// `create` on a schema already loaded (a bulk import loads it once).
pub async fn create_with<C: ConnectionTrait>(
    db: &C,
    s: &OrgSchema,
    org_id: i64,
    actor: &Actor,
    input: &LinkInput,
) -> Result<LinkView> {
    let Some(lt) = s.link_type(&input.link_type).cloned() else {
        return Err(super::invalid("link_type", FIELD_INVALID));
    };
    retired(&lt)?;
    let (sid, tid) = lt.ordered(
        parse_id("source_id", &input.source_id)?,
        parse_id("target_id", &input.target_id)?,
    );
    let src = find(db, org_id, sid).await?;
    let tgt = find(db, org_id, tid).await?;
    if src.valid_to.is_some() || tgt.valid_to.is_some() {
        return Err(OntologyError::NotFound);
    }
    if src.erased_at.is_some() || tgt.erased_at.is_some() {
        return Err(OntologyError::Erased);
    }
    if src.id == tgt.id
        || !lt.allows(&lt.key, &src.type_key, &tgt.type_key, &|t, i| {
            s.implements(t, i)
        })
        || never_linked(s, &src.type_key, &tgt.type_key)
    {
        return Err(OntologyError::LinkNotAllowed);
    }
    for t in [&src.type_key, &tgt.type_key] {
        if let Some(def) = s.object_type(t) {
            if !role_allows(&actor.role, def.write_role) {
                return Err(OntologyError::WriteForbidden);
            }
        }
    }
    super::opposition::check_links(db, s, org_id, &[(&src, &tgt)]).await?;
    if lt.member_only {
        check_member_only(db, org_id, actor, src.id).await?;
    }
    let attrs = check_values(&lt.attributes, &input.attributes)
        .map_err(|(f, t)| super::invalid(format!("attributes.{f}"), t))?;
    let now: DateTimeWithTimeZone = chrono::Utc::now().into();
    let from = parse_instant("valid_from", input.valid_from.as_deref())?.unwrap_or(now);
    if from > now {
        return Err(super::invalid("valid_from", FIELD_INVALID));
    }
    let to = parse_instant("valid_to", input.valid_to.as_deref())?;
    if to.is_some_and(|to| to < from || to > now) {
        return Err(super::invalid("valid_to", FIELD_INVALID));
    }
    // Cardinalities bind open links only: a closed link is history.
    let open = to.is_none();
    if lt.key == REL_DEPICTS
        && attrs
            .get(DEPICTS_POSE)
            .and_then(Value::as_str)
            .is_some_and(|p| !pnex_core::ontology::pose_valid(p))
    {
        return Err(super::invalid(
            format!("attributes.{DEPICTS_POSE}"),
            FIELD_INVALID,
        ));
    }
    if lt.key == REL_DEPICTS {
        main_allowed(&attrs)?;
        // A closed picture is history: it is no one's main image.
        if !open && is_main(&Value::Object(attrs.clone())) {
            return Err(super::invalid(
                format!("attributes.{DEPICTS_MAIN}"),
                FIELD_INVALID,
            ));
        }
    }
    if open && lt.key == REL_MEASURES {
        // The bound property must be a `series` of the target type, fed by
        // one device at a time.
        let prop = attrs
            .get(MEASURES_PROPERTY)
            .and_then(Value::as_str)
            .unwrap_or_default();
        let is_series = s.object_type(&tgt.type_key).is_some_and(|d| {
            d.properties
                .iter()
                .any(|p| p.key == prop && matches!(p.kind, PropertyKind::Series { .. }))
        });
        if !is_series {
            return Err(super::invalid(
                format!("attributes.{MEASURES_PROPERTY}"),
                FIELD_INVALID,
            ));
        }
        if attrs
            .get(MEASURES_METRIC)
            .and_then(Value::as_str)
            .is_none_or(str::is_empty)
        {
            return Err(super::invalid(
                format!("attributes.{MEASURES_METRIC}"),
                FIELD_REQUIRED,
            ));
        }
        let bound = Condition::all()
            .add(resource_edges::Column::TargetObjectId.eq(tgt.id))
            .add(Expr::cust_with_values(
                "attributes ->> 'property' = $1",
                [prop],
            ));
        if open_exists(db, org_id, &lt.key, bound).await? {
            return Err(OntologyError::LinkCardinality);
        }
    }
    if open
        && lt.one_target
        && open_exists(
            db,
            org_id,
            &lt.key,
            resource_edges::Column::SourceObjectId
                .eq(src.id)
                .into_condition(),
        )
        .await?
    {
        return Err(OntologyError::LinkCardinality);
    }
    if open
        && lt.one_source
        && open_exists(
            db,
            org_id,
            &lt.key,
            resource_edges::Column::TargetObjectId
                .eq(tgt.id)
                .into_condition(),
        )
        .await?
    {
        return Err(OntologyError::LinkCardinality);
    }
    if open && is_identity_link(&lt.key) {
        check_identity(db, org_id, &lt.key, src.id, tgt.id).await?;
    }
    // A closed link too: a read at a past date would join them.
    if lt.key == REL_SAME_AS
        && !by_person(db, actor).await?
        && (s.type_role(&src.type_key) == Some(pnex_core::ontology::roles::PERSON)
            || (has_records(db, org_id, src.id).await? && has_records(db, org_id, tgt.id).await?))
    {
        return Err(OntologyError::IdentityPerson);
    }
    let new = resource_edges::ActiveModel {
        org_id: Set(org_id),
        relation: Set(lt.key.clone()),
        source_kind: Set(src.type_key.clone()),
        source_id: Set(src.native_id.clone()),
        target_kind: Set(tgt.type_key.clone()),
        target_id: Set(tgt.native_id.clone()),
        attributes: Set(Value::Object(attrs)),
        valid_from: Set(from),
        valid_to: Set(to),
        source_ref: Set(Some(actor.source_ref.clone())),
        ai_generated: Set(actor.ai.generated),
        ai_model: Set(actor.ai.model.clone()),
        approved_by: Set(actor.ai.approved_by),
        ..Default::default()
    };
    // A refused INSERT would abort the transaction of a caller that accepts an open link.
    let row = resource_edges::Entity::insert(new)
        .on_conflict(OnConflict::new().do_nothing().to_owned())
        .exec_with_returning(db)
        .await
        .map_err(|e| match e {
            DbErr::RecordNotFound(_) => OntologyError::KeyTaken,
            e => e.into(),
        })?;
    if open && lt.key == REL_DEPICTS && is_main(&row.attributes) {
        clear_main(db, org_id, actor, tgt.id, row.id).await?;
    }
    let v = views(db, org_id, &[row]).await?.remove(0);
    let events: &[&str] = if open {
        &["link.open"]
    } else {
        &["link.open", "link.close"]
    };
    let written = events
        .iter()
        .flat_map(|kind| Change::link(org_id, kind, &actor.source_ref, &v))
        .collect();
    changes::write(db, written).await?;
    Ok(v)
}

/// Replaces the attributes of a link, open or closed (a source added, a note
/// corrected). The ends, the type and the validity stay: those are a new link.
/// Revision of a link of the org, as its views give it.
pub async fn revision<C: ConnectionTrait>(db: &C, org_id: i64, id: i64) -> Result<String> {
    let row = resource_edges::Entity::find_by_id(id)
        .filter(resource_edges::Column::OrgId.eq(org_id))
        .one(db)
        .await?
        .ok_or(OntologyError::NotFound)?;
    Ok(crate::services::item_revision::of(&row.updated_at))
}

pub async fn update<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    actor: &Actor,
    id: i64,
    attributes: &Map<String, Value>,
) -> Result<LinkView> {
    update_with(
        db,
        &schema(db, org_id).await?,
        org_id,
        actor,
        id,
        attributes,
    )
    .await
}

/// `update` on a schema already loaded (a bulk import loads it once).
pub async fn update_with<C: ConnectionTrait>(
    db: &C,
    s: &OrgSchema,
    org_id: i64,
    actor: &Actor,
    id: i64,
    attributes: &Map<String, Value>,
) -> Result<LinkView> {
    let row = resource_edges::Entity::find_by_id(id)
        .filter(resource_edges::Column::OrgId.eq(org_id))
        .one(db)
        .await?
        .ok_or(OntologyError::NotFound)?;
    for t in [&row.source_kind, &row.target_kind] {
        if let Some(def) = s.object_type(t) {
            if !role_allows(&actor.role, def.write_role) {
                return Err(OntologyError::WriteForbidden);
            }
        }
    }
    let Some(lt) = s.link_type(&row.relation) else {
        return Err(OntologyError::NotFound);
    };
    if lt.member_only && !by_member(actor) {
        return Err(OntologyError::LinkMemberOnly);
    }
    // A binding's attributes carry its uniqueness (measures) or a checked
    // pose (depicts): rebind instead. Only the main image of a picture changes in place.
    if lt.key == REL_MEASURES {
        return Err(super::invalid("attributes", FIELD_INVALID));
    }
    let attrs = check_values(&lt.attributes, attributes)
        .map_err(|(f, t)| super::invalid(format!("attributes.{f}"), t))?;
    let main = lt.key == REL_DEPICTS && is_main(&Value::Object(attrs.clone()));
    if lt.key == REL_DEPICTS {
        let but_main = |a: &Map<String, Value>| {
            let mut a = a.clone();
            a.remove(DEPICTS_MAIN);
            a
        };
        let held = row.attributes.as_object().cloned().unwrap_or_default();
        if but_main(&attrs) != but_main(&held) {
            return Err(super::invalid("attributes", FIELD_INVALID));
        }
        main_allowed(&attrs)?;
        if main && row.valid_to.is_some() {
            return Err(super::invalid(
                format!("attributes.{DEPICTS_MAIN}"),
                FIELD_INVALID,
            ));
        }
    }
    let before = document(views(db, org_id, &[row]).await?.remove(0));
    let now: DateTimeWithTimeZone = chrono::Utc::now().into();
    resource_edges::Entity::update_many()
        .col_expr(
            resource_edges::Column::Attributes,
            Expr::value(Value::Object(attrs)),
        )
        .col_expr(resource_edges::Column::UpdatedAt, Expr::value(now))
        .filter(resource_edges::Column::Id.eq(id))
        .exec(db)
        .await?;
    let row = resource_edges::Entity::find_by_id(id)
        .one(db)
        .await?
        .ok_or(OntologyError::NotFound)?;
    if let (true, Some(target)) = (main, row.target_object_id) {
        clear_main(db, org_id, actor, target, row.id).await?;
    }
    let v = views(db, org_id, &[row]).await?.remove(0);
    let mut written = Change::link(org_id, "link.update", &actor.source_ref, &v);
    written
        .iter_mut()
        .for_each(|c| c.before = before.clone().into());
    changes::write(db, written.into()).await?;
    Ok(v)
}

fn is_main(attrs: &Value) -> bool {
    attrs.get(DEPICTS_MAIN).and_then(Value::as_bool) == Some(true)
}

/// A main image is a picture: never a 3D model nor a voice (cases.md D1511).
fn main_allowed(attrs: &Map<String, Value>) -> Result<()> {
    let role = attrs
        .get(DEPICTS_ROLE)
        .and_then(Value::as_str)
        .unwrap_or_default();
    if is_main(&Value::Object(attrs.clone())) && !MAIN_ROLES.contains(&role) {
        return Err(super::invalid(
            format!("attributes.{DEPICTS_MAIN}"),
            FIELD_INVALID,
        ));
    }
    Ok(())
}

/// One open picture holds the main image of an object (cases.md D1511): the others lose
/// it, each change journaled. A bulk write does not clear them: the read takes the latest.
async fn clear_main<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    actor: &Actor,
    target: Uuid,
    keep: i64,
) -> Result<()> {
    let rows = resource_edges::Entity::find()
        .filter(resource_edges::Column::OrgId.eq(org_id))
        .filter(resource_edges::Column::Relation.eq(REL_DEPICTS))
        .filter(resource_edges::Column::TargetObjectId.eq(target))
        .filter(resource_edges::Column::ValidTo.is_null())
        .filter(resource_edges::Column::Id.ne(keep))
        .all(db)
        .await?;
    let now: DateTimeWithTimeZone = chrono::Utc::now().into();
    for row in rows.into_iter().filter(|r| is_main(&r.attributes)) {
        let before = document(
            views(db, org_id, std::slice::from_ref(&row))
                .await?
                .remove(0),
        );
        let mut attrs = row.attributes.as_object().cloned().unwrap_or_default();
        attrs.remove(DEPICTS_MAIN);
        resource_edges::Entity::update_many()
            .col_expr(
                resource_edges::Column::Attributes,
                Expr::value(Value::Object(attrs)),
            )
            .col_expr(resource_edges::Column::UpdatedAt, Expr::value(now))
            .filter(resource_edges::Column::Id.eq(row.id))
            .exec(db)
            .await?;
        let row = resource_edges::Entity::find_by_id(row.id)
            .one(db)
            .await?
            .ok_or(OntologyError::NotFound)?;
        let v = views(db, org_id, &[row]).await?.remove(0);
        let mut written = Change::link(org_id, "link.update", &actor.source_ref, &v);
        written
            .iter_mut()
            .for_each(|c| c.before = before.clone().into());
        changes::write(db, written.into()).await?;
    }
    Ok(())
}

/// The main image of each object of `ids` that has one (cases.md D1511): the media of its
/// latest open `depicts` link marked `main`, as (object, media object, media id in the
/// library). The caller masks what the reader may not see.
pub async fn main_pictures<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    ids: &[Uuid],
) -> Result<Vec<(Uuid, Uuid, String)>> {
    let rows = resource_edges::Entity::find()
        .filter(resource_edges::Column::OrgId.eq(org_id))
        .filter(resource_edges::Column::Relation.eq(REL_DEPICTS))
        .filter(resource_edges::Column::TargetObjectId.is_in(ids.to_vec()))
        .filter(resource_edges::Column::ValidTo.is_null())
        .order_by_asc(resource_edges::Column::Id)
        .all(db)
        .await?;
    let mut main: HashMap<Uuid, (Uuid, String)> = HashMap::new();
    for r in rows.into_iter().filter(|r| is_main(&r.attributes)) {
        if let (Some(t), Some(s)) = (r.target_object_id, r.source_object_id) {
            main.insert(t, (s, r.source_id));
        }
    }
    Ok(main.into_iter().map(|(t, (s, m))| (t, s, m)).collect())
}

/// Closes an open link at `valid_to` (default now): it stays as history.
pub async fn close<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    actor: &Actor,
    id: i64,
    valid_to: Option<&str>,
) -> Result<LinkView> {
    let s = schema(db, org_id).await?;
    let row = resource_edges::Entity::find_by_id(id)
        .filter(resource_edges::Column::OrgId.eq(org_id))
        .filter(resource_edges::Column::ValidTo.is_null())
        .one(db)
        .await?
        .ok_or(OntologyError::NotFound)?;
    for t in [&row.source_kind, &row.target_kind] {
        if let Some(def) = s.object_type(t) {
            if !role_allows(&actor.role, def.write_role) {
                return Err(OntologyError::WriteForbidden);
            }
        }
    }
    if s.link_type(&row.relation).is_some_and(|l| l.member_only) && !by_member(actor) {
        return Err(OntologyError::LinkMemberOnly);
    }
    let now: DateTimeWithTimeZone = chrono::Utc::now().into();
    let to = parse_instant("valid_to", valid_to)?.unwrap_or(now);
    if to < row.valid_from || to > now {
        return Err(super::invalid("valid_to", FIELD_INVALID));
    }
    resource_edges::Entity::update_many()
        .col_expr(resource_edges::Column::ValidTo, Expr::value(to))
        .col_expr(resource_edges::Column::UpdatedAt, Expr::value(now))
        .filter(resource_edges::Column::Id.eq(id))
        .exec(db)
        .await?;
    let row = resource_edges::Entity::find_by_id(id)
        .one(db)
        .await?
        .ok_or(OntologyError::NotFound)?;
    let v = views(db, org_id, &[row]).await?.remove(0);
    let written = Change::link(org_id, "link.close", &actor.source_ref, &v);
    changes::write(db, written.into()).await?;
    Ok(v)
}

use sea_orm::sea_query::IntoCondition;

// ─────────────────────────── bulk (pipelines.md D347) ───────────────────────────

const BULK_CHUNK: usize = super::objects::BULK_CHUNK;

fn bulk_stmt(sql: &str, values: Vec<sea_orm::Value>) -> sea_orm::Statement {
    sea_orm::Statement::from_sql_and_values(sea_orm::DatabaseBackend::Postgres, sql, values)
}

/// Open links of `relation` among `ids` on one side (`column` =
/// `source_object_id` or `target_object_id`).
async fn open_on<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    relation: &str,
    column: &str,
    ids: Vec<Uuid>,
) -> Result<bool> {
    for chunk in ids.chunks(BULK_CHUNK) {
        let hit = db
            .query_one_raw(bulk_stmt(
                &format!(
                    "SELECT 1 AS hit FROM resource_edges WHERE org_id = $1 AND relation = $2 \
                       AND valid_to IS NULL AND {column} = ANY($3) LIMIT 1"
                ),
                vec![org_id.into(), relation.into(), chunk.to_vec().into()],
            ))
            .await?;
        if hit.is_some() {
            return Ok(true);
        }
    }
    Ok(false)
}

/// A row of a bulk link insert; a `Value` per link costs several times it.
#[derive(serde::Serialize)]
struct NewEdge<'a> {
    relation: &'a str,
    source_kind: &'a str,
    source_id: &'a str,
    target_kind: &'a str,
    target_id: &'a str,
    source_object_id: Uuid,
    target_object_id: Uuid,
    attributes: Map<String, Value>,
    valid_from: String,
}

/// `create_with` for many open links (imports): the same checks, ends
/// loaded and cardinalities checked per batch. `measures`, `depicts`, identity
/// links and links given a `valid_to` keep the one-by-one path.
pub async fn create_many_with<C: ConnectionTrait>(
    db: &C,
    s: &OrgSchema,
    org_id: i64,
    actor: &Actor,
    inputs: &[LinkInput],
) -> Result<()> {
    let mut parsed = Vec::with_capacity(inputs.len());
    for input in inputs {
        let (a, b) = (
            parse_id("source_id", &input.source_id)?,
            parse_id("target_id", &input.target_id)?,
        );
        parsed.push(match s.link_type(&input.link_type) {
            Some(lt) => lt.ordered(a, b),
            None => (a, b),
        });
    }
    let mut ends: HashMap<Uuid, objects::Model> = HashMap::new();
    let mut all: Vec<Uuid> = parsed.iter().flat_map(|(a, b)| [*a, *b]).collect();
    all.sort_unstable();
    all.dedup();
    for chunk in all.chunks(BULK_CHUNK) {
        // Only the ends' identity is read: their properties are not kept.
        ends.extend(
            refs(db, org_id, chunk.iter().copied())
                .await?
                .into_iter()
                .map(|(id, mut o)| {
                    o.properties = Value::Null;
                    (id, o)
                }),
        );
    }
    // Cardinalities first, on the ids alone: checked once the links of the
    // run are inserted, they would find themselves.
    let mut one: HashMap<(&str, &str), Vec<Uuid>> = HashMap::new();
    for (input, (sid, tid)) in inputs.iter().zip(&parsed) {
        let Some(lt) = s.link_type(&input.link_type) else {
            return Err(super::invalid("link_type", FIELD_INVALID));
        };
        retired(lt)?;
        if lt.key == REL_MEASURES || lt.key == REL_DEPICTS || input.valid_to.is_some() {
            continue;
        }
        if lt.one_target {
            one.entry((lt.key.as_str(), "source_object_id"))
                .or_default()
                .push(*sid);
        }
        if lt.one_source {
            one.entry((lt.key.as_str(), "target_object_id"))
                .or_default()
                .push(*tid);
        }
    }
    for ((relation, column), mut ids) in one {
        let n = ids.len();
        ids.sort_unstable();
        ids.dedup();
        if ids.len() != n || open_on(db, org_id, relation, column, ids).await? {
            return Err(OntologyError::LinkCardinality);
        }
    }
    // A link that would recreate a person who objected is left out, the
    // rest of the run goes on (crm.md D447).
    let pairs: Vec<_> = parsed
        .iter()
        .filter_map(|(a, b)| Some((ends.get(a)?, ends.get(b)?)))
        .collect();
    let opposed = super::opposition::opposed_pairs(db, s, org_id, &pairs).await?;
    // Then batch by batch: checked, inserted, journaled (only a batch of
    // rows is held at a time; the caller's transaction keeps it all or
    // nothing).
    let now: DateTimeWithTimeZone = chrono::Utc::now().into();
    for (batch, ids) in inputs.chunks(BULK_CHUNK).zip(parsed.chunks(BULK_CHUNK)) {
        let mut recs: Vec<NewEdge> = Vec::with_capacity(batch.len());
        for (input, (sid, tid)) in batch.iter().zip(ids) {
            let Some(lt) = s.link_type(&input.link_type) else {
                return Err(super::invalid("link_type", FIELD_INVALID));
            };
            if opposed.contains(&(*sid, *tid)) {
                continue;
            }
            if lt.key == REL_MEASURES
                || lt.key == REL_DEPICTS
                || is_identity_link(&lt.key)
                || input.valid_to.is_some()
            {
                create_with(db, s, org_id, actor, input).await?;
                continue;
            }
            let (Some(src), Some(tgt)) = (ends.get(sid), ends.get(tid)) else {
                return Err(OntologyError::NotFound);
            };
            if src.valid_to.is_some() || tgt.valid_to.is_some() {
                return Err(OntologyError::NotFound);
            }
            // An erased end is left out like an opposed one (D446).
            if src.erased_at.is_some() || tgt.erased_at.is_some() {
                continue;
            }
            if src.id == tgt.id
                || !lt.allows(&lt.key, &src.type_key, &tgt.type_key, &|t, i| {
                    s.implements(t, i)
                })
                || never_linked(s, &src.type_key, &tgt.type_key)
            {
                return Err(OntologyError::LinkNotAllowed);
            }
            for t in [&src.type_key, &tgt.type_key] {
                if let Some(def) = s.object_type(t) {
                    if !role_allows(&actor.role, def.write_role) {
                        return Err(OntologyError::WriteForbidden);
                    }
                }
            }
            let attrs = check_values(&lt.attributes, &input.attributes)
                .map_err(|(f, t)| super::invalid(format!("attributes.{f}"), t))?;
            let from = parse_instant("valid_from", input.valid_from.as_deref())?.unwrap_or(now);
            if from > now {
                return Err(super::invalid("valid_from", FIELD_INVALID));
            }
            recs.push(NewEdge {
                relation: &lt.key,
                source_kind: &src.type_key,
                source_id: &src.native_id,
                target_kind: &tgt.type_key,
                target_id: &tgt.native_id,
                source_object_id: src.id,
                target_object_id: tgt.id,
                attributes: attrs,
                valid_from: from.to_rfc3339(),
            });
        }
        if recs.is_empty() {
            continue;
        }
        let rows = resource_edges::Entity::find()
            .from_raw_sql(bulk_stmt(
                "INSERT INTO resource_edges (org_id, relation, source_kind, source_id, \
                   target_kind, target_id, source_object_id, target_object_id, attributes, \
                   valid_from, source_ref, ai_generated, ai_model, approved_by) \
                 SELECT $1, u.relation, u.source_kind, u.source_id, u.target_kind, u.target_id, \
                   u.source_object_id, u.target_object_id, u.attributes, u.valid_from, $2, \
                   $4, $5, $6 \
                 FROM jsonb_to_recordset($3::jsonb) AS u(relation text, source_kind text, \
                   source_id text, target_kind text, target_id text, source_object_id uuid, \
                   target_object_id uuid, attributes jsonb, valid_from timestamptz) \
                 RETURNING *",
                vec![
                    org_id.into(),
                    actor.source_ref.clone().into(),
                    serde_json::to_value(&recs).unwrap_or_default().into(),
                    actor.ai.generated.into(),
                    actor.ai.model.clone().into(),
                    actor.ai.approved_by.into(),
                ],
            ))
            .all(db)
            .await
            .map_err(|e| match e.sql_err() {
                Some(sea_orm::SqlErr::UniqueConstraintViolation(_)) => OntologyError::KeyTaken,
                _ => e.into(),
            })?;
        let written = views_from(&rows, &ends)
            .iter()
            .flat_map(|v| Change::link(org_id, "link.open", &actor.source_ref, v))
            .collect();
        changes::write(db, written).await?;
    }
    Ok(())
}

/// `update_with` for many links (imports): attributes replaced in one
/// statement per batch.
pub async fn update_many_with<C: ConnectionTrait>(
    db: &C,
    s: &OrgSchema,
    org_id: i64,
    actor: &Actor,
    inputs: &[(i64, Map<String, Value>)],
) -> Result<()> {
    for chunk in inputs.chunks(BULK_CHUNK) {
        let ids: Vec<i64> = chunk.iter().map(|(id, _)| *id).collect();
        let rows: HashMap<i64, resource_edges::Model> = resource_edges::Entity::find()
            .filter(resource_edges::Column::OrgId.eq(org_id))
            .filter(resource_edges::Column::Id.is_in(ids))
            .all(db)
            .await?
            .into_iter()
            .map(|r| (r.id, r))
            .collect();
        let mut recs = Vec::with_capacity(chunk.len());
        let mut before_rows = Vec::with_capacity(chunk.len());
        for (id, attributes) in chunk {
            let row = rows.get(id).ok_or(OntologyError::NotFound)?;
            for t in [&row.source_kind, &row.target_kind] {
                if let Some(def) = s.object_type(t) {
                    if !role_allows(&actor.role, def.write_role) {
                        return Err(OntologyError::WriteForbidden);
                    }
                }
            }
            let Some(lt) = s.link_type(&row.relation) else {
                return Err(OntologyError::NotFound);
            };
            if lt.key == REL_MEASURES || lt.key == REL_DEPICTS {
                return Err(super::invalid("attributes", FIELD_INVALID));
            }
            let attrs = check_values(&lt.attributes, attributes)
                .map_err(|(f, t)| super::invalid(format!("attributes.{f}"), t))?;
            recs.push(serde_json::json!({ "id": id, "attributes": attrs }));
            before_rows.push(row.clone());
        }
        let before: HashMap<i64, Value> = views(db, org_id, &before_rows)
            .await?
            .into_iter()
            .map(|v| (v.id, document(v)))
            .collect();
        let updated = resource_edges::Entity::find()
            .from_raw_sql(bulk_stmt(
                "UPDATE resource_edges e SET attributes = u.attributes, updated_at = now() \
                 FROM jsonb_to_recordset($2::jsonb) AS u(id bigint, attributes jsonb) \
                 WHERE e.org_id = $1 AND e.id = u.id \
                 RETURNING e.*",
                vec![org_id.into(), Value::Array(recs).into()],
            ))
            .all(db)
            .await?;
        let mut written = Vec::with_capacity(updated.len() * 2);
        for v in views(db, org_id, &updated).await? {
            for mut c in Change::link(org_id, "link.update", &actor.source_ref, &v) {
                c.before = before.get(&v.id).cloned().unwrap_or_default().into();
                written.push(c);
            }
        }
        changes::write(db, written).await?;
    }
    Ok(())
}

/// D1403: no group of `same_as` links holds two objects said to be different. The group is
/// followed whole: A same as B, B same as C and A different from C is refused.
/// The lock holds until the transaction of the caller ends.
pub(super) async fn check_identity<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    key: &str,
    a: Uuid,
    b: Uuid,
) -> Result<()> {
    use crate::services::db_lock::{ns, xact_lock};
    xact_lock(db, ns::ONTOLOGY_IDENTITY, org_id).await?;
    // `same_as` would join both groups; `different_from` only asks whether `b` is in the
    // group of `a`.
    let (starts, arg, conflict): (_, sea_orm::Value, _) = if key == REL_SAME_AS {
        (
            vec![a, b],
            REL_DIFFERENT_FROM.into(),
            "resource_edges d WHERE d.org_id = $1 AND d.relation = $4 AND d.valid_to IS NULL \
               AND d.source_object_id IN (SELECT id FROM grp) \
               AND d.target_object_id IN (SELECT id FROM grp)",
        )
    } else {
        (vec![a], b.into(), "grp WHERE id = $4")
    };
    let hit = db
        .query_one_raw(bulk_stmt(
            &format!(
                "WITH RECURSIVE grp(id) AS ( \
                   SELECT unnest($2::uuid[]) \
                   UNION \
                   SELECT CASE WHEN e.source_object_id = g.id THEN e.target_object_id \
                               ELSE e.source_object_id END \
                   FROM grp g JOIN resource_edges e ON e.org_id = $1 AND e.relation = $3 \
                     AND e.valid_to IS NULL \
                     AND (e.source_object_id = g.id OR e.target_object_id = g.id) \
                 ) SELECT 1 AS hit FROM {conflict} LIMIT 1"
            ),
            vec![org_id.into(), starts.into(), REL_SAME_AS.into(), arg],
        ))
        .await?;
    match hit {
        Some(_) => Err(OntologyError::IdentityConflict),
        None => Ok(()),
    }
}

/// Does the object already stand with another record of the same entity?
async fn has_records<C: ConnectionTrait>(db: &C, org_id: i64, id: Uuid) -> Result<bool> {
    Ok(open_exists(
        db,
        org_id,
        REL_SAME_AS,
        Condition::any()
            .add(resource_edges::Column::SourceObjectId.eq(id))
            .add(resource_edges::Column::TargetObjectId.eq(id)),
    )
    .await?)
}

/// D933: either end's type refuses the other's, in both directions.
fn never_linked(s: &OrgSchema, a: &str, b: &str) -> bool {
    s.object_type(a).is_some_and(|d| d.refuses_link_with(b))
        || s.object_type(b).is_some_and(|d| d.refuses_link_with(a))
}

/// D742: a `member_only` link is written by a member, from a case holding
/// its source (directly, or attached to one of its events). An import or a
/// service has no member behind it.
async fn check_member_only<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    actor: &Actor,
    source: Uuid,
) -> Result<()> {
    if !by_member(actor) {
        return Err(OntologyError::LinkMemberOnly);
    }
    let in_case = db
        .query_one_raw(sea_orm::Statement::from_sql_and_values(
            sea_orm::DatabaseBackend::Postgres,
            "SELECT 1 AS x FROM resource_edges WHERE org_id = $1 AND valid_to IS NULL \
               AND ((relation = $2 AND source_object_id = $3) \
                 OR (relation = $4 AND target_object_id = $3)) LIMIT 1",
            vec![
                org_id.into(),
                pnex_core::ontology::REL_IN_CASE.into(),
                source.into(),
                pnex_core::ontology::REL_INVOLVES.into(),
            ],
        ))
        .await?;
    if in_case.is_none() {
        return Err(OntologyError::LinkMemberOnly);
    }
    Ok(())
}

/// A member acting by hand: not an import, a flow, a service or the
/// assistant (their `source_ref` is `import:`, `flow:`, `assistant:`…), nor
/// an AI client that holds the member's token (SEC-128).
fn by_member(actor: &Actor) -> bool {
    actor.user_id.is_some()
        && actor.source_ref.starts_with("manual:")
        && actor.performer == Some(pnex_core::ontology::schema::Performer::Human)
}

/// A person's own decision: written by hand, or a proposal that person accepted. Neither the
/// assistant acting for them, nor an automatic rule (it names no user), nor an agent whose
/// service account accepts its own call (D1405).
async fn by_person<C: ConnectionTrait>(db: &C, actor: &Actor) -> Result<bool> {
    let Some(user) = actor.user_id else {
        return Ok(false);
    };
    if !by_member(actor) && !actor.source_ref.starts_with("proposal:") {
        return Ok(false);
    }
    Ok(db
        .query_one_raw(sea_orm::Statement::from_sql_and_values(
            sea_orm::DatabaseBackend::Postgres,
            "SELECT 1 AS x FROM users WHERE id = $1 AND NOT is_service",
            vec![user.into()],
        ))
        .await?
        .is_some())
}
