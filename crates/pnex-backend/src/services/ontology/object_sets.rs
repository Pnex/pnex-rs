//! Saved filters and object sets (ontology-evolution.md D1440, D1441). A set holds a query, never its
//! result: whoever runs it sees their own objects.

use pnex_core::err_codes::{FIELD_INVALID, FIELD_MAX_LENGTH, FIELD_REQUIRED};
use pnex_core::ontology::api::{OntologyQuery, QUERY_LIMIT_MAX};
use pnex_core::ontology::object_set::{
    ComparePart, CompareQuery, CompareResult, ObjectSetInput, ObjectSetView, SetShare,
    SetShareKind, COMPARE_MAX, DESCRIPTION_MAX, NAME_MAX, PER_AUTHOR_MAX, SHARES_MAX,
};
use pnex_core::ontology::proposal::{Assignee, AssigneeKind};
use sea_orm::{
    ConnectionTrait, DatabaseBackend, DatabaseConnection, DbErr, QueryResult, Statement,
};
use serde_json::json;
use uuid::Uuid;

use super::query::DEFAULT_LIMIT;
use super::{invalid, proposal_routing, OntologyError, Result};

/// The caller: what they may read and change.
#[derive(Clone, Copy)]
pub struct Reader {
    pub org_id: i64,
    pub user_id: i64,
    /// Changes any set, and the filters whose author left.
    pub admin: bool,
    /// Sharing and naming a set of the org are the choices of a person.
    pub person: bool,
}

fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(DatabaseBackend::Postgres, sql, values)
}

/// `$1` org, `$2` caller, `$3` admin: the filters and sets the caller may use.
const VISIBLE: &str = "s.org_id = $1 AND (s.key IS NOT NULL OR s.author_id = $2 \
    OR s.shared @> '[{\"kind\":\"org\"}]' \
    OR s.shared @> jsonb_build_array(jsonb_build_object('kind', 'user', 'ref', $2::text)) \
    OR EXISTS (SELECT 1 FROM iam_team_members tm JOIN iam_teams t ON t.id = tm.team_id \
         WHERE t.org_id = $1 AND tm.user_id = $2 AND s.shared @> \
           jsonb_build_array(jsonb_build_object('kind', 'team', 'ref', t.id::text))) \
    OR ($3 AND s.author_id IS NULL AND s.shared <> '[]'::jsonb))";

const SELECT: &str = "SELECT s.id, s.key, s.name, s.description, s.query, s.shared, s.author_id, \
    s.version, coalesce(nullif(trim(u.full_name), ''), u.email) AS author, \
    to_char(s.updated_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"') AS updated_at \
    FROM object_sets s LEFT JOIN users u ON u.id = s.author_id";

impl Reader {
    fn values(&self) -> Vec<sea_orm::Value> {
        vec![self.org_id.into(), self.user_id.into(), self.admin.into()]
    }

    fn edits(&self, key: Option<&str>, author: Option<i64>) -> bool {
        author == Some(self.user_id) || (self.admin && (key.is_some() || author.is_none()))
    }

    fn view(&self, r: &QueryResult) -> std::result::Result<ObjectSetView, DbErr> {
        let author: Option<i64> = r.try_get("", "author_id")?;
        let key: Option<String> = r.try_get("", "key")?;
        let json = |e: serde_json::Error| DbErr::Json(e.to_string());
        let editable = self.edits(key.as_deref(), author);
        let shared: Vec<SetShare> =
            serde_json::from_value(r.try_get("", "shared")?).map_err(json)?;
        Ok(ObjectSetView {
            id: r.try_get::<Uuid>("", "id")?.to_string(),
            name: r.try_get("", "name")?,
            description: r.try_get("", "description")?,
            query: serde_json::from_value(r.try_get("", "query")?).map_err(json)?,
            shared: if editable { shared } else { Vec::new() },
            author: r.try_get("", "author")?,
            mine: author == Some(self.user_id),
            editable,
            version: r.try_get("", "version")?,
            updated_at: r.try_get("", "updated_at")?,
            key,
        })
    }
}

/// The filters and sets the caller may use, by name; `type_key` keeps those that start there.
pub async fn list(
    db: &DatabaseConnection,
    who: &Reader,
    type_key: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<(i64, Vec<ObjectSetView>)> {
    let mut values = who.values();
    values.push(type_key.map(str::to_string).into());
    let only = format!("{VISIBLE} AND ($4::text IS NULL OR s.query ->> 'type_key' = $4)");
    let count = db
        .query_one_raw(stmt(
            &format!("SELECT count(*) AS n FROM object_sets s WHERE {only}"),
            values.clone(),
        ))
        .await?
        .map_or(Ok(0), |r| r.try_get("", "n"))?;
    values.extend([limit.into(), offset.into()]);
    let rows = db
        .query_all_raw(stmt(
            &format!("{SELECT} WHERE {only} ORDER BY lower(s.name), s.id LIMIT $5 OFFSET $6"),
            values,
        ))
        .await?;
    let rows = rows.iter().map(|r| who.view(r));
    Ok((count, rows.collect::<std::result::Result<_, _>>()?))
}

/// Ids of every filter and set the caller may use.
pub(super) async fn visible_ids(
    db: &DatabaseConnection,
    who: &Reader,
) -> Result<std::collections::HashSet<String>> {
    let sql = format!("SELECT s.id::text AS id FROM object_sets s WHERE {VISIBLE}");
    let rows = db.query_all_raw(stmt(&sql, who.values())).await?;
    let ids = rows.iter().map(|r| r.try_get("", "id"));
    Ok(ids.collect::<std::result::Result<_, _>>()?)
}

/// One filter or set; 404 when the caller may not use it.
pub async fn get(db: &DatabaseConnection, who: &Reader, id: Uuid) -> Result<ObjectSetView> {
    let mut values = who.values();
    values.push(id.into());
    let row = db
        .query_one_raw(stmt(
            &format!("{SELECT} WHERE {VISIBLE} AND s.id = $4"),
            values,
        ))
        .await?
        .ok_or(OntologyError::NotFound)?;
    Ok(who.view(&row)?)
}

/// The query of the org's set `key`: anyone in the org may use one.
pub(crate) async fn query_of<C: sea_orm::ConnectionTrait>(
    db: &C,
    org_id: i64,
    key: &str,
) -> Result<Option<OntologyQuery>> {
    let row = db
        .query_one_raw(stmt(
            "SELECT query FROM object_sets WHERE org_id = $1 AND key = $2",
            vec![org_id.into(), key.into()],
        ))
        .await?;
    row.map(|r| {
        serde_json::from_value(r.try_get("", "query")?)
            .map_err(|e| DbErr::Json(e.to_string()).into())
    })
    .transpose()
}

/// What a save stores; running the query is its check.
async fn checked(
    db: &DatabaseConnection,
    who: &Reader,
    input: &ObjectSetInput,
    hide: super::redact::Redaction,
) -> Result<Vec<sea_orm::Value>> {
    let long = |field: &str, max: usize| invalid(field, format!("{FIELD_MAX_LENGTH}:{max}"));
    let name = input.name.trim();
    if name.is_empty() {
        return Err(invalid("name", FIELD_REQUIRED));
    }
    if name.chars().count() > NAME_MAX {
        return Err(long("name", NAME_MAX));
    }
    let description = input.description.trim();
    if description.chars().count() > DESCRIPTION_MAX {
        return Err(long("description", DESCRIPTION_MAX));
    }
    if input.shared.len() > SHARES_MAX {
        return Err(long("shared", SHARES_MAX));
    }
    let mut shared = input.shared.clone();
    shared.sort();
    shared.dedup();
    for s in &shared {
        let kind = match s.kind {
            SetShareKind::User => AssigneeKind::User,
            SetShareKind::Team => AssigneeKind::Team,
            SetShareKind::Org if s.reference.is_empty() => continue,
            SetShareKind::Org => return Err(invalid("shared", FIELD_INVALID)),
        };
        let reference = s.reference.clone();
        // Stored as compared: the id alone.
        if reference.trim() != reference {
            return Err(invalid("shared", FIELD_INVALID));
        }
        proposal_routing::check_assignee(db, who.org_id, &Assignee { kind, reference }, "shared")
            .await?;
    }
    let mut query = input.query.clone();
    // A set that names another could name itself.
    if input.key.is_some() && query.object_set.is_some() {
        return Err(invalid("query.object_set", FIELD_INVALID));
    }
    (query.limit, query.offset) = (Some(1), None);
    super::query::run(db, None, who.org_id, &query, hide).await?;
    query.limit = None;
    Ok(vec![
        name.into(),
        description.into(),
        json!(query).into(),
        json!(shared).into(),
    ])
}

fn taken(e: DbErr) -> OntologyError {
    match e.sql_err() {
        Some(sea_orm::SqlErr::UniqueConstraintViolation(_)) => OntologyError::KeyTaken,
        _ => e.into(),
    }
}

fn check_key(key: Option<&str>) -> Result<()> {
    match key {
        Some(k) if !pnex_core::ontology::schema::valid_key(k) => Err(invalid("key", FIELD_INVALID)),
        _ => Ok(()),
    }
}

pub async fn create(
    db: &DatabaseConnection,
    who: &Reader,
    input: &ObjectSetInput,
    hide: super::redact::Redaction,
) -> Result<ObjectSetView> {
    check_key(input.key.as_deref())?;
    let stored = checked(db, who, input, hide).await?;
    let id = Uuid::new_v4();
    let mut values = vec![
        id.into(),
        who.org_id.into(),
        who.user_id.into(),
        input.key.clone().into(),
        PER_AUTHOR_MAX.into(),
    ];
    values.extend(stored);
    let done = db
        .execute_raw(stmt(
            "INSERT INTO object_sets (id, org_id, author_id, key, name, description, query, shared) \
             SELECT $1, $2, $3, $4, $6, $7, $8, $9 WHERE \
               (SELECT count(*) FROM object_sets WHERE org_id = $2 AND author_id = $3) < $5",
            values,
        ))
        .await
        .map_err(taken)?;
    if done.rows_affected() == 0 {
        return Err(invalid(
            "filters",
            format!("{FIELD_MAX_LENGTH}:{PER_AUTHOR_MAX}"),
        ));
    }
    get(db, who, id).await
}

/// Changes a filter or a set. An admin who changes one without an author becomes its author.
pub async fn update(
    db: &DatabaseConnection,
    who: &Reader,
    id: Uuid,
    input: &ObjectSetInput,
    hide: super::redact::Redaction,
) -> Result<ObjectSetView> {
    let held = get(db, who, id).await?;
    if !held.editable || (!who.person && (held.key.is_some() || !held.shared.is_empty())) {
        return Err(OntologyError::NotAuthor);
    }
    let Some(expected) = input.expected_version else {
        return Err(invalid("expected_version", FIELD_REQUIRED));
    };
    // What names a set would lose it.
    if held.key.is_some() && input.key != held.key {
        return Err(invalid("key", FIELD_INVALID));
    }
    check_key(input.key.as_deref())?;
    let stored = checked(db, who, input, hide).await?;
    let mut values = vec![
        id.into(),
        who.org_id.into(),
        who.user_id.into(),
        input.key.clone().into(),
        expected.into(),
    ];
    values.extend(stored);
    let done = db
        .execute_raw(stmt(
            "UPDATE object_sets SET key = $4, name = $6, description = $7, query = $8, \
               shared = $9, author_id = coalesce(author_id, $3), version = version + 1, \
               updated_at = now() WHERE id = $1 AND org_id = $2 AND version = $5",
            values,
        ))
        .await
        .map_err(taken)?;
    let now = get(db, who, id).await?;
    if done.rows_affected() == 0 {
        return Err(OntologyError::VersionConflict {
            current: now.version,
        });
    }
    Ok(now)
}

/// What would stop working without the org's set `key`, ten names at most.
// shortcut: a page is not searched, its content is a CRDT; it shows the error when it reads.
async fn users_of(db: &DatabaseConnection, org_id: i64, key: &str) -> Result<Vec<String>> {
    let rows = db
        .query_all_raw(stmt(
            "SELECT name FROM ( \
               SELECT name FROM rules WHERE org_id = $1 AND condition ->> 'object_set' = $2 \
               UNION ALL SELECT f.name FROM flows f \
                 JOIN flow_versions v ON v.id = f.deployed_version_id \
                 WHERE f.org_id = $1 AND jsonb_path_exists(v.graph, \
                   '$.nodes[*].config.object_set ? (@ == $k)', jsonb_build_object('k', $2::text)) \
               UNION ALL SELECT d.name FROM dashboards d JOIN dashboard_versions v \
                   ON v.dashboard_id = d.id AND v.version_number = d.current_version_number \
                 WHERE d.org_id = $1 AND jsonb_path_exists(v.layout, \
                   '$.**.query.object_set ? (@ == $k)', jsonb_build_object('k', $2::text)) \
               UNION ALL SELECT name FROM apps WHERE org_id = $1 AND jsonb_path_exists(object_sets, \
                   '$.*.query.object_set ? (@ == $k)', jsonb_build_object('k', $2::text)) \
             ) used ORDER BY name LIMIT 10",
            vec![org_id.into(), key.into()],
        ))
        .await?;
    let names = rows.iter().map(|r| r.try_get("", "name"));
    Ok(names.collect::<std::result::Result<_, _>>()?)
}

pub async fn delete(db: &DatabaseConnection, who: &Reader, id: Uuid) -> Result<()> {
    let held = get(db, who, id).await?;
    if !held.editable {
        return Err(OntologyError::NotAuthor);
    }
    if let Some(key) = &held.key {
        let names = users_of(db, who.org_id, key).await?;
        if !names.is_empty() {
            return Err(OntologyError::SetInUse { names });
        }
    }
    db.execute_raw(stmt(
        "DELETE FROM object_sets WHERE id = $1 AND org_id = $2",
        vec![id.into(), who.org_id.into()],
    ))
    .await?;
    Ok(())
}

/// What two queries share and what only one of them selects.
pub async fn compare(
    db: &DatabaseConnection,
    org_id: i64,
    q: &CompareQuery,
    hide: super::redact::Redaction,
) -> Result<CompareResult> {
    let side = async |name: &str, query| {
        let ids = super::query::every_id(db, org_id, query, hide.clone(), COMPARE_MAX).await?;
        if ids.len() > COMPARE_MAX {
            return Err(invalid(name, format!("{FIELD_MAX_LENGTH}:{COMPARE_MAX}")));
        }
        Ok(ids)
    };
    let (left, right) = (side("left", &q.left).await?, side("right", &q.right).await?);
    let only = |a: &[Uuid], b: &[Uuid]| -> Vec<Uuid> {
        let missing = a.iter().filter(|id| b.binary_search(id).is_err());
        missing.copied().collect()
    };
    let (only_left, only_right) = (only(&left, &right), only(&right, &left));
    let both = left.len() - only_left.len();
    let part = match q.part {
        ComparePart::OnlyLeft => only_left.clone(),
        ComparePart::OnlyRight => only_right.clone(),
        ComparePart::Both => {
            let shared = left.iter().filter(|id| right.binary_search(id).is_ok());
            shared.copied().collect()
        }
    };
    let limit = q.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, QUERY_LIMIT_MAX);
    Ok(CompareResult {
        both: both as i64,
        only_left: only_left.len() as i64,
        only_right: only_right.len() as i64,
        ids: part
            .iter()
            .skip(q.offset.unwrap_or(0) as usize)
            .take(limit as usize)
            .map(Uuid::to_string)
            .collect(),
    })
}

/// A member leaves the org: the filters they kept for themselves go, the others stay
/// without an author, for an admin to take over, and nothing is shared with them any more.
pub async fn forget_member<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    user_id: i64,
) -> std::result::Result<(), DbErr> {
    let who = || vec![org_id.into(), user_id.into()];
    db.execute_raw(stmt(
        "UPDATE object_sets SET shared = (SELECT coalesce(jsonb_agg(e), '[]'::jsonb) \
           FROM jsonb_array_elements(shared) e \
           WHERE e <> jsonb_build_object('kind', 'user', 'ref', $2::text)) \
         WHERE org_id = $1 AND shared @> \
           jsonb_build_array(jsonb_build_object('kind', 'user', 'ref', $2::text))",
        who(),
    ))
    .await?;
    db.execute_raw(stmt(
        "DELETE FROM object_sets WHERE org_id = $1 AND author_id = $2 AND key IS NULL \
         AND shared = '[]'::jsonb",
        who(),
    ))
    .await?;
    db.execute_raw(stmt(
        "UPDATE object_sets SET author_id = NULL WHERE org_id = $1 AND author_id = $2",
        who(),
    ))
    .await?;
    Ok(())
}
