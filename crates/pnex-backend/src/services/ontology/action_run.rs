//! An action that writes by itself (ontology-evolution.md D1438): its declared writes in one
//! transaction, all or nothing, and their undo by the author while nothing moved (D1439).

use pnex_core::err_codes::FIELD_REQUIRED;
use pnex_core::ontology::action_write::{param_of, resolve, ActionRefusal, ActionWrite, Caller};
use pnex_core::ontology::api::{LinkInput, ObjectInput};
use pnex_core::ontology::proposal::{ProposalDecision, ProposalStatus, REASON_MAX};
use pnex_core::ontology::schema::Performer;
use pnex_core::ontology::{ActionDef, LinkTypeDef};
use sea_orm::{
    ColumnTrait, Condition, ConnectionTrait, DatabaseBackend, DatabaseConnection, EntityTrait,
    QueryFilter, QueryOrder, QuerySelect, Statement, TransactionTrait,
};
use serde_json::{Map, Value};
use uuid::Uuid;

use super::changes::{self, Change};
use super::{links, objects, proposals, schema, Actor, OntologyError, OrgSchema, Result};
use crate::models::_entities::sea_orm_active_enums::OrgMemberRole;
use crate::models::_entities::{objects as object_rows, resource_edges};

type Instant = sea_orm::prelude::DateTimeWithTimeZone;

/// Provenance action of an undo.
pub const ACTION_UNDO: &str = "action.undo";

/// What the writes of an action do, its parameters replaced.
#[derive(Debug, Default)]
pub struct Planned {
    pub set: Map<String, Value>,
    /// Link type, target, attributes.
    pub opens: Vec<(String, String, Map<String, Value>)>,
    pub closes: Vec<i64>,
}

/// What a run changed.
#[derive(Debug, Default)]
pub struct Written {
    pub links_opened: Vec<i64>,
    pub links_closed: Vec<i64>,
}

/// Who runs the action, as its conditions read them (D1438).
pub async fn caller<C: ConnectionTrait>(db: &C, org_id: i64, actor: &Actor) -> Result<Caller> {
    let teams = db
        .query_all_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT t.id::text AS id FROM iam_team_members tm JOIN iam_teams t ON t.id = tm.team_id \
             WHERE t.org_id = $1 AND tm.user_id = $2",
            vec![org_id.into(), actor.user_id.into()],
        ))
        .await?;
    let teams = teams.iter().map(|r| r.try_get("", "id"));
    Ok(Caller {
        role: crate::services::iam::managed_role(&actor.role).key.clone(),
        teams: teams.collect::<std::result::Result<_, _>>()?,
    })
}

/// The messages of the conditions that do not hold.
pub fn refusals(
    action: &ActionDef,
    object: &object_rows::Model,
    params: &Map<String, Value>,
    caller: &Caller,
) -> Vec<ActionRefusal> {
    let empty = Map::new();
    let props = object.properties.as_object().unwrap_or(&empty);
    action
        .conditions
        .iter()
        .filter(|c| !c.holds(props, params, caller))
        .map(|c| ActionRefusal {
            message: c.message.clone(),
            messages: c.messages.clone(),
        })
        .collect()
}

/// The open links of `lt` from the object, to `target` when given.
async fn open_links<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    lt: &LinkTypeDef,
    object: Uuid,
    target: Option<Uuid>,
) -> Result<Vec<i64>> {
    use resource_edges::Column as E;
    let side = |from: E, to: E| {
        Condition::all()
            .add(from.eq(object))
            .add_option(target.map(|t| to.eq(t)))
    };
    let mut ends = Condition::any().add(side(E::SourceObjectId, E::TargetObjectId));
    if lt.symmetric {
        ends = ends.add(side(E::TargetObjectId, E::SourceObjectId));
    }
    Ok(resource_edges::Entity::find()
        .select_only()
        .column(E::Id)
        .filter(E::OrgId.eq(org_id))
        .filter(E::Relation.eq(lt.key.as_str()))
        .filter(E::ValidTo.is_null())
        .filter(ends)
        .order_by_asc(E::Id)
        .into_tuple()
        .all(db)
        .await?)
}

/// Replaces the parameters in the declared writes of `action`. Reads only.
pub async fn plan<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    s: &OrgSchema,
    action: &ActionDef,
    object: Uuid,
    params: &Map<String, Value>,
) -> Result<Planned> {
    let mut out = Planned::default();
    let target_of = |declared: &str| {
        let key = param_of(declared).unwrap_or(declared);
        let id = params.get(key).and_then(Value::as_str);
        id.map(String::from)
            .ok_or_else(|| super::invalid(format!("params.{key}"), FIELD_REQUIRED))
    };
    for (i, w) in action.writes.iter().enumerate() {
        let known = |key: &str, field: &str| {
            s.link_type(key).ok_or_else(|| {
                let at = format!("actions.{}.writes.{i}.{field}", action.key);
                super::invalid(at, pnex_core::err_codes::FIELD_INVALID)
            })
        };
        match w {
            ActionWrite::Set { set } => out
                .set
                .extend(set.iter().map(|(k, v)| (k.clone(), resolve(v, params)))),
            ActionWrite::Link {
                link,
                target,
                attributes,
            } => {
                known(link, "link")?;
                let attributes = attributes
                    .iter()
                    .map(|(k, v)| (k.clone(), resolve(v, params)))
                    .collect();
                out.opens
                    .push((link.clone(), target_of(target)?, attributes));
            }
            ActionWrite::Unlink { unlink, target } => {
                let lt = known(unlink, "unlink")?;
                let target = match target {
                    Some(t) => Some(Uuid::parse_str(&target_of(t)?).map_err(|_| {
                        super::invalid("params", pnex_core::err_codes::FIELD_INVALID_UUID)
                    })?),
                    None => None,
                };
                for id in open_links(db, org_id, lt, object, target).await? {
                    if !out.closes.contains(&id) {
                        out.closes.push(id);
                    }
                }
            }
        }
    }
    Ok(out)
}

async fn locked<C: ConnectionTrait>(db: &C, org_id: i64, id: Uuid) -> Result<object_rows::Model> {
    object_rows::Entity::find_by_id(id)
        .filter(object_rows::Column::OrgId.eq(org_id))
        .filter(object_rows::Column::ValidTo.is_null())
        .lock_exclusive()
        .one(db)
        .await?
        .ok_or(OntologyError::NotFound)
}

/// Writes `props` as the whole document of `row`; the page of a case this concludes.
async fn write_object<C: ConnectionTrait>(
    db: &C,
    s: &OrgSchema,
    org_id: i64,
    actor: &Actor,
    row: &object_rows::Model,
    title: String,
    properties: Map<String, Value>,
) -> Result<Option<String>> {
    let input = ObjectInput {
        type_key: row.type_key.clone(),
        title,
        properties,
        expected_version: Some(row.version),
    };
    let (_, page) = objects::update_in_with(db, s, org_id, actor, row.id, &input).await?;
    Ok(page)
}

/// Marks the proposal of a machine accepted, while it is open and its object unchanged.
async fn accept<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    actor: &Actor,
    id: Uuid,
    version: i32,
    d: &ProposalDecision,
) -> Result<()> {
    let open = db
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT base_version FROM proposals \
             WHERE id = $1 AND org_id = $2 AND status = 'proposed' FOR UPDATE",
            vec![id.into(), org_id.into()],
        ))
        .await?
        .ok_or(OntologyError::ProposalDecided)?;
    if open.try_get::<Option<i32>>("", "base_version")? != Some(version) {
        return Err(OntologyError::VersionConflict { current: version });
    }
    let reason = d.reason.as_deref().map(str::trim).filter(|r| !r.is_empty());
    let reason = reason.map(|r| r.chars().take(REASON_MAX).collect());
    let done = proposals::mark_accepted(db, org_id, actor, id, &id.to_string(), reason).await?;
    proposals::decided_changes(db, org_id, actor, &done, ProposalStatus::Accepted).await
}

/// Accepts the proposal of an action that writes nothing itself: its flows are the whole
/// action, so `send` runs before the commit, and a failure leaves the proposal open.
pub async fn accept_sent(
    db: &DatabaseConnection,
    org_id: i64,
    actor: &Actor,
    (id, d): (Uuid, &ProposalDecision),
    object_id: Uuid,
    send: impl std::future::Future<Output = Result<()>>,
) -> Result<()> {
    changes::deferred(async {
        let txn = db.begin().await?;
        let row = locked(&txn, org_id, object_id).await?;
        accept(&txn, org_id, actor, id, row.version, d).await?;
        send.await?;
        txn.commit().await?;
        changes::flush();
        Ok(())
    })
    .await
}

/// Applies the declared writes of `action` in one transaction and keeps the run. The
/// conditions are read again on the locked object: it may have changed since the dialog.
/// With `accepts`, the run is the proposal `run_id`, accepted with the writes or not at all.
pub async fn run(
    db: &DatabaseConnection,
    org_id: i64,
    actor: &Actor,
    run_id: Uuid,
    object_id: Uuid,
    action: &ActionDef,
    params: &Map<String, Value>,
    accepts: Option<&ProposalDecision>,
) -> Result<Written> {
    let (written, page) = changes::deferred(async {
        let s = schema(db, org_id).await?;
        let txn = db.begin().await?;
        let out = write_in(
            &txn, &s, org_id, actor, run_id, object_id, action, params, accepts,
        )
        .await?;
        txn.commit().await?;
        changes::flush();
        Ok::<_, OntologyError>(out)
    })
    .await?;
    if let Some(page) = page {
        super::cases::on_concluded(db, org_id, actor, &page).await;
    }
    Ok(written)
}

/// Takes back run `run_id`: the previous values in a new version, the links it opened closed
/// and those it closed opened again. Everything comes back, or nothing: refused when the
/// object or one of these links moved since. The rights are those of the caller now.
pub async fn undo(db: &DatabaseConnection, org_id: i64, actor: &Actor, run_id: Uuid) -> Result<()> {
    if actor.performer != Some(Performer::Human) {
        return Err(OntologyError::WriteForbidden);
    }
    changes::deferred(async {
        let s = schema(db, org_id).await?;
        let txn = db.begin().await?;
        let run = txn
            .query_one_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "SELECT object_id, type_key, action, user_id, before_at, object_version, \
                   links_opened, links_closed, links_at, undone_at \
                 FROM action_runs WHERE id = $1 AND org_id = $2 FOR UPDATE",
                vec![run_id.into(), org_id.into()],
            ))
            .await?
            .ok_or(OntologyError::NotFound)?;
        let author: Option<i64> = run.try_get("", "user_id")?;
        let admin = matches!(actor.role, OrgMemberRole::Owner | OrgMemberRole::Admin);
        if !admin && (author.is_none() || author != actor.user_id) {
            return Err(OntologyError::WriteForbidden);
        }
        let object_id: Uuid = run.try_get("", "object_id")?;
        let rules = super::row_policies::rules_of(&txn, org_id, actor.user_id.unwrap_or(0)).await?;
        let gone = super::row_policies::out_of_rows(&txn, org_id, &rules, [object_id].into());
        if !gone.await?.is_empty() {
            return Err(OntologyError::NotFound);
        }
        let row = locked(&txn, org_id, object_id).await?;
        let opened: Vec<i64> = run.try_get("", "links_opened")?;
        let closed: Vec<i64> = run.try_get("", "links_closed")?;
        let ids: Vec<i64> = opened.iter().chain(&closed).copied().collect();
        let edges = resource_edges::Entity::find()
            .filter(resource_edges::Column::OrgId.eq(org_id))
            .filter(resource_edges::Column::Id.is_in(ids.clone()))
            .lock_exclusive()
            .all(&txn)
            .await?;
        // Its attributes may have changed since, without closing it.
        let links_at: Option<Instant> = run.try_get("", "links_at")?;
        let undone: Option<Instant> = run.try_get("", "undone_at")?;
        let moved = undone.is_some()
            || row.version != run.try_get::<i32>("", "object_version")?
            || edges.len() != ids.len()
            || edges
                .iter()
                .any(|e| e.valid_to.is_none() != opened.contains(&e.id) || Some(e.updated_at) > links_at);
        if moved {
            return Err(OntologyError::ActionChangedSince);
        }
        if let Some(at) = run.try_get::<Option<Instant>>("", "before_at")? {
            let state = txn
                .query_one_raw(Statement::from_sql_and_values(
                    DatabaseBackend::Postgres,
                    "SELECT title, properties FROM object_versions WHERE object_id = $1 AND at = $2",
                    vec![object_id.into(), at.into()],
                ))
                .await?
                .ok_or(OntologyError::ActionChangedSince)?;
            let props: Value = state.try_get("", "properties")?;
            let props = props.as_object().cloned().unwrap_or_default();
            let title = state.try_get("", "title")?;
            write_object(&txn, &s, org_id, actor, &row, title, props).await?;
        }
        for id in &opened {
            links::close(&txn, org_id, actor, *id, None).await?;
        }
        for e in edges.iter().filter(|e| closed.contains(&e.id)) {
            let (Some(source), Some(target)) = (e.source_object_id, e.target_object_id) else {
                return Err(OntologyError::ActionChangedSince);
            };
            let input = LinkInput {
                link_type: e.relation.clone(),
                source_id: source.to_string(),
                target_id: target.to_string(),
                attributes: e.attributes.as_object().cloned().unwrap_or_default(),
                ..Default::default()
            };
            links::create_with(&txn, &s, org_id, actor, &input).await?;
        }
        txn.execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "UPDATE action_runs SET undone_at = now() WHERE id = $1",
            vec![run_id.into()],
        ))
        .await?;
        changes::write(
            &txn,
            vec![Change {
                org_id,
                action: ACTION_UNDO.into(),
                object_id: object_id.to_string(),
                type_key: row.type_key,
                source_ref: actor.source_ref.clone(),
                before: Value::Null.into(),
                after: serde_json::json!({
                    "action": run.try_get::<String>("", "action")?,
                    "invocation_id": run_id,
                })
                .into(),
            }],
        )
        .await?;
        txn.commit().await?;
        changes::flush();
        Ok(())
    })
    .await
}

/// The writes of one action inside `txn`, which the caller commits: a scenario replays
/// them in a transaction it rolls back (D1448). Returns what changed and the page of a
/// case it concluded.
#[allow(clippy::too_many_arguments)]
pub(super) async fn write_in<C: ConnectionTrait>(
    txn: &C,
    s: &OrgSchema,
    org_id: i64,
    actor: &Actor,
    run_id: Uuid,
    object_id: Uuid,
    action: &ActionDef,
    params: &Map<String, Value>,
    accepts: Option<&ProposalDecision>,
) -> Result<(Written, Option<String>)> {
    let row = locked(txn, org_id, object_id).await?;
    if let Some(d) = accepts {
        accept(txn, org_id, actor, run_id, row.version, d).await?;
    }
    let refused = refusals(action, &row, params, &caller(txn, org_id, actor).await?);
    if !refused.is_empty() {
        return Err(OntologyError::ActionRefused { refused });
    }
    let planned = plan(txn, org_id, s, action, object_id, params).await?;
    let mut before_at = None;
    let mut page = None;
    if !planned.set.is_empty() {
        before_at = Some(super::convert::keep_state(txn, object_id).await?);
        let mut props = row.properties.as_object().cloned().unwrap_or_default();
        props.extend(planned.set);
        let title = row.title.clone();
        page = write_object(txn, s, org_id, actor, &row, title, props).await?;
    }
    let mut out = Written::default();
    // Closed first: a link type may accept one target only.
    for id in planned.closes {
        links::close(txn, org_id, actor, id, None).await?;
        out.links_closed.push(id);
    }
    for (link_type, target_id, attributes) in planned.opens {
        let input = LinkInput {
            link_type,
            source_id: object_id.to_string(),
            target_id,
            attributes,
            ..Default::default()
        };
        let link = links::create_with(txn, s, org_id, actor, &input).await?;
        out.links_opened.push(link.id);
    }
    let version = locked(txn, org_id, object_id).await?.version;
    txn.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "INSERT INTO action_runs (id, org_id, object_id, type_key, action, user_id, \
           before_at, object_version, links_opened, links_closed, links_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, (SELECT max(updated_at) \
           FROM resource_edges WHERE org_id = $2 AND id = ANY($9 || $10)))",
        vec![
            run_id.into(),
            org_id.into(),
            object_id.into(),
            row.type_key.into(),
            action.key.clone().into(),
            actor.user_id.into(),
            before_at.into(),
            version.into(),
            out.links_opened.clone().into(),
            out.links_closed.clone().into(),
        ],
    ))
    .await?;
    Ok((out, page))
}
