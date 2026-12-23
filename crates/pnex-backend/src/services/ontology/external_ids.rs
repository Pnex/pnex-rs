//! External identity (ontology-identity.md D369): the id an object or a link carries
//! in an outside system, one per target and system, one target per org,
//! system, external id and kind. Org from the principal (R1); writes keep
//! the type's write role (D188) and never touch an erased shell (D446).

use pnex_core::err_codes::{FIELD_INVALID, FIELD_MAX_LENGTH};
use pnex_core::ontology::external::{
    external_id_of, Direction, ExternalIdInput, ExternalIdView, VERSION_MAX,
};
use pnex_core::ontology::schema::valid_key;
use sea_orm::prelude::DateTimeWithTimeZone;
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseBackend, EntityTrait, FromQueryResult, QueryFilter,
    Statement,
};
use uuid::Uuid;

use super::objects::{find, require_role};
use super::{invalid, schema, Actor, OntologyError, Result};
use crate::models::_entities::resource_edges;

/// What an identity names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Object(Uuid),
    Link(i64),
}

impl Target {
    fn col(self) -> &'static str {
        match self {
            Self::Object(_) => "object_id",
            Self::Link(_) => "edge_id",
        }
    }

    fn value(self) -> sea_orm::Value {
        match self {
            Self::Object(id) => id.into(),
            Self::Link(id) => id.into(),
        }
    }
}

#[derive(Debug, FromQueryResult)]
struct Row {
    system: String,
    external_id: String,
    version: Option<String>,
    direction: String,
    object_id: Option<Uuid>,
    edge_id: Option<i64>,
    synced_at: DateTimeWithTimeZone,
    created_at: DateTimeWithTimeZone,
    updated_at: DateTimeWithTimeZone,
}

impl Row {
    fn view(self) -> ExternalIdView {
        ExternalIdView {
            system: self.system,
            external_id: self.external_id,
            version: self.version,
            direction: Direction::parse(&self.direction).unwrap_or(Direction::Both),
            object_id: self.object_id.map(|id| id.to_string()),
            link_id: self.edge_id,
            synced_at: self.synced_at.to_rfc3339(),
            created_at: self.created_at.to_rfc3339(),
            updated_at: self.updated_at.to_rfc3339(),
        }
    }
}

const COLUMNS: &str =
    "system, external_id, version, direction, object_id, edge_id, synced_at, created_at, updated_at";

fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(DatabaseBackend::Postgres, sql, values)
}

fn check_system(system: &str) -> Result<()> {
    if valid_key(system) {
        Ok(())
    } else {
        Err(invalid("system", FIELD_INVALID))
    }
}

/// The target exists in the org; a write also needs the type's write role
/// and refuses an erased object.
async fn check_target<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    target: Target,
    writer: Option<&Actor>,
) -> Result<()> {
    match target {
        Target::Object(id) => {
            let o = find(db, org_id, id).await?;
            let Some(actor) = writer else {
                return Ok(());
            };
            if o.erased_at.is_some() {
                return Err(OntologyError::Erased);
            }
            let s = schema(db, org_id).await?;
            let def = s.object_type(&o.type_key).ok_or(OntologyError::NotFound)?;
            require_role(def, actor)
        }
        Target::Link(id) => resource_edges::Entity::find_by_id(id)
            .filter(resource_edges::Column::OrgId.eq(org_id))
            .one(db)
            .await?
            .map(|_| ())
            .ok_or(OntologyError::NotFound),
    }
}

/// The identities of a target, by system.
pub async fn list<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    target: Target,
) -> Result<Vec<ExternalIdView>> {
    check_target(db, org_id, target, None).await?;
    let rows = Row::find_by_statement(stmt(
        &format!(
            "SELECT {COLUMNS} FROM external_ids WHERE org_id = $1 AND {} = $2 ORDER BY system",
            target.col()
        ),
        vec![org_id.into(), target.value()],
    ))
    .all(db)
    .await?;
    Ok(rows.into_iter().map(Row::view).collect())
}

/// Writes or replaces the identity of `target` in `system`.
pub async fn put<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    actor: &Actor,
    target: Target,
    system: &str,
    input: &ExternalIdInput,
) -> Result<ExternalIdView> {
    check_system(system)?;
    let external_id =
        external_id_of(&input.external_id).ok_or_else(|| invalid("external_id", FIELD_INVALID))?;
    if input
        .version
        .as_ref()
        .is_some_and(|v| v.chars().count() > VERSION_MAX)
    {
        return Err(invalid(
            "version",
            format!("{FIELD_MAX_LENGTH}:{VERSION_MAX}"),
        ));
    }
    check_target(db, org_id, target, Some(actor)).await?;
    if let Some(expected) = &input.expected_version {
        let stored = db
            .query_one_raw(stmt(
                &format!(
                    "SELECT version FROM external_ids WHERE {} = $1 AND system = $2 FOR UPDATE",
                    target.col()
                ),
                vec![target.value(), system.into()],
            ))
            .await?
            .map(|r| r.try_get::<Option<String>>("", "version"))
            .transpose()?
            .flatten();
        if stored.as_ref() != Some(expected) {
            return Err(OntologyError::ExternalVersionConflict { current: stored });
        }
    }
    write(
        db,
        org_id,
        target,
        system,
        &external_id,
        input.version.clone(),
        input.direction,
    )
    .await
}

/// The identity read from a source, written with the target it created
/// (flow `object_upsert`, import mapping): `in`, no version.
pub async fn attach_new<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    target: Target,
    system: &str,
    external_id: &str,
) -> Result<()> {
    write(db, org_id, target, system, external_id, None, Direction::In)
        .await
        .map(|_| ())
}

/// `attach_new` in bulk, for the objects an import created (D347): two
/// statements per system and batch, not per row.
pub async fn attach_many<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    system: &str,
    ids: &[(Uuid, String)],
) -> Result<()> {
    for chunk in ids.chunks(super::objects::BULK_CHUNK) {
        let (objects, keys): (Vec<Uuid>, Vec<String>) = chunk.iter().cloned().unzip();
        db.execute_raw(stmt(
            "DELETE FROM external_ids WHERE org_id = $1 AND system = $2
               AND external_id = ANY($3) AND object_id IN (
                 SELECT id FROM objects WHERE org_id = $1 AND valid_to IS NOT NULL)",
            vec![org_id.into(), system.into(), keys.clone().into()],
        ))
        .await?;
        db.execute_raw(stmt(
            "INSERT INTO external_ids (org_id, object_id, system, external_id, direction)
             SELECT $1, o, $2, k, 'in' FROM unnest($3::uuid[], $4::text[]) AS t(o, k)",
            vec![org_id.into(), system.into(), objects.into(), keys.into()],
        ))
        .await
        .map_err(taken)?;
    }
    Ok(())
}

/// The identity a tool gave a record that a write-back created (ontology.md D1069): PneX
/// sent it, so its direction is `out`.
pub(crate) async fn written_back<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    object_id: Uuid,
    system: &str,
    external_id: &str,
) -> Result<ExternalIdView> {
    write(
        db,
        org_id,
        Target::Object(object_id),
        system,
        external_id,
        None,
        Direction::Out,
    )
    .await
}

async fn write<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    target: Target,
    system: &str,
    external_id: &str,
    version: Option<String>,
    direction: Direction,
) -> Result<ExternalIdView> {
    let col = target.col();
    // Held by another target: refused while that one is live; an archived
    // object or a closed link gives it up.
    let holder = db
        .query_one_raw(stmt(
            &format!(
                "SELECT x.id, COALESCE(
                   (SELECT o.valid_to IS NULL FROM objects o WHERE o.id = x.object_id),
                   (SELECT e.valid_to IS NULL FROM resource_edges e WHERE e.id = x.edge_id)
                 ) AS live
                 FROM external_ids x
                 WHERE x.org_id = $1 AND x.system = $2 AND x.external_id = $3
                   AND x.{col} IS NOT NULL AND x.{col} <> $4
                 FOR UPDATE OF x"
            ),
            vec![
                org_id.into(),
                system.into(),
                external_id.into(),
                target.value(),
            ],
        ))
        .await?;
    if let Some(h) = holder {
        if h.try_get::<Option<bool>>("", "live")?.unwrap_or(false) {
            return Err(OntologyError::ExternalIdTaken);
        }
        db.execute_raw(stmt(
            "DELETE FROM external_ids WHERE id = $1",
            vec![h.try_get::<i64>("", "id")?.into()],
        ))
        .await?;
    }
    let row = Row::find_by_statement(stmt(
        &format!(
            "INSERT INTO external_ids (org_id, {col}, system, external_id, version, direction)
             VALUES ($1, $2, $3, $4, $5, $6)
             ON CONFLICT ({col}, system) DO UPDATE SET external_id = EXCLUDED.external_id,
               version = EXCLUDED.version, direction = EXCLUDED.direction,
               synced_at = now(), updated_at = now()
             RETURNING {COLUMNS}"
        ),
        vec![
            org_id.into(),
            target.value(),
            system.into(),
            external_id.into(),
            version.into(),
            direction.wire().into(),
        ],
    ))
    .one(db)
    .await
    .map_err(taken)?
    .ok_or(OntologyError::NotFound)?;
    Ok(row.view())
}

/// A concurrent writer took the identity between the check and the insert.
fn taken(e: sea_orm::DbErr) -> OntologyError {
    let m = e.to_string();
    if m.contains("external_ids_object_key") || m.contains("external_ids_edge_key") {
        OntologyError::ExternalIdTaken
    } else {
        e.into()
    }
}

/// Removes the identity of `target` in `system`.
pub async fn delete<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    actor: &Actor,
    target: Target,
    system: &str,
) -> Result<()> {
    check_system(system)?;
    check_target(db, org_id, target, Some(actor)).await?;
    let r = db
        .execute_raw(stmt(
            &format!(
                "DELETE FROM external_ids WHERE org_id = $1 AND {} = $2 AND system = $3",
                target.col()
            ),
            vec![org_id.into(), target.value(), system.into()],
        ))
        .await?;
    if r.rows_affected() == 0 {
        return Err(OntologyError::NotFound);
    }
    Ok(())
}

/// The identity `external_id` of `system` on an object (`link` false) or a
/// link of the org.
pub async fn resolve<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    system: &str,
    external_id: &str,
    link: bool,
) -> Result<ExternalIdView> {
    check_system(system)?;
    let external_id =
        external_id_of(external_id).ok_or_else(|| invalid("external_id", FIELD_INVALID))?;
    let col = if link { "edge_id" } else { "object_id" };
    Row::find_by_statement(stmt(
        &format!(
            "SELECT {COLUMNS} FROM external_ids
             WHERE org_id = $1 AND system = $2 AND external_id = $3 AND {col} IS NOT NULL"
        ),
        vec![org_id.into(), system.into(), external_id.into()],
    ))
    .one(db)
    .await?
    .map(Row::view)
    .ok_or(OntologyError::NotFound)
}

/// The identities of `ids` (objects of the org), system → external id,
/// in one statement.
pub async fn of_objects<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    ids: &[Uuid],
) -> Result<std::collections::HashMap<Uuid, std::collections::BTreeMap<String, String>>> {
    let mut out: std::collections::HashMap<Uuid, std::collections::BTreeMap<String, String>> =
        Default::default();
    if ids.is_empty() {
        return Ok(out);
    }
    let rows = db
        .query_all_raw(stmt(
            "SELECT object_id, system, external_id FROM external_ids
             WHERE org_id = $1 AND object_id = ANY($2)",
            vec![org_id.into(), ids.to_vec().into()],
        ))
        .await?;
    for r in rows {
        out.entry(r.try_get("", "object_id")?)
            .or_default()
            .insert(r.try_get("", "system")?, r.try_get("", "external_id")?);
    }
    Ok(out)
}

/// An erased object keeps no identity (D610): its shell row stays, so the
/// cascade does not fire.
pub async fn forget_object<C: ConnectionTrait>(db: &C, org_id: i64, id: Uuid) -> Result<()> {
    db.execute_raw(stmt(
        "DELETE FROM external_ids WHERE org_id = $1 AND object_id = $2",
        vec![org_id.into(), id.into()],
    ))
    .await?;
    Ok(())
}
