//! Branches (ontology-evolution.md D1449): definitions changed together. A change is a
//! `branch_change` proposal of the branch; nothing else holds it. Each read replays the
//! changes in a transaction rolled back at the end, through the same writes as the routes
//! that change a type, a link type, a flow or an application. Once submitted, each change
//! is decided alone in the inbox; the merge applies them all in one transaction, by a
//! person. A flow is saved, never deployed.

use pnex_core::ontology::api::{LinkTypeInput, ObjectTypeInput, ObjectTypeView};
use pnex_core::ontology::branch::{
    unresolved, BranchChange, BranchChangeInput, BranchChangeKind, BranchInput, BranchMergeInput,
    BranchStatus, BranchView, Keep, BRANCH_DAYS, CHANGES_MAX,
};
use pnex_core::ontology::proposal::ProposalStatus;
use pnex_core::ontology::schema::Performer;
use pnex_core::provenance::Provenance;
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseBackend, DatabaseConnection, EntityTrait, QueryFilter,
    QueryResult, Statement, TransactionTrait,
};
use serde_json::Value;
use uuid::Uuid;

use super::{changes, invalid, link_types, proposals, schema, types, Actor, OntologyError, Result};
use crate::models::_entities::flows;
use crate::services::apps::AppError;
use crate::services::flow::FlowWriteError;

/// Branches listed at most, newest first.
const LIST_MAX: i64 = 500;

/// The changes a replay plays: neither replaced nor refused.
const LIVE: &str = "status IN ('draft', 'proposed', 'accepted')";

const SELECT: &str = "SELECT b.id, b.name, \
    CASE WHEN b.status IN ('open', 'submitted') AND b.expires_at < now() THEN 'discarded' \
      ELSE b.status END AS status, \
    b.created_by, b.created_at, b.expires_at, \
    (SELECT count(*) FROM proposals p WHERE p.branch_id = b.id \
       AND p.status <> 'superseded') AS change_count \
    FROM branches b";

fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(DatabaseBackend::Postgres, sql, values)
}

/// One change as stored.
struct Stored {
    id: Uuid,
    kind: BranchChangeKind,
    key: String,
    def: Value,
    status: ProposalStatus,
    base_version: i64,
    created_at: String,
}

fn view_of(r: &QueryResult) -> Result<BranchView> {
    let status: String = r.try_get("", "status")?;
    let at = |k: &str| -> Result<String> {
        Ok(r.try_get::<sea_orm::prelude::DateTimeWithTimeZone>("", k)?
            .to_rfc3339())
    };
    Ok(BranchView {
        id: r.try_get::<Uuid>("", "id")?.to_string(),
        name: r.try_get("", "name")?,
        status: BranchStatus::parse(&status).unwrap_or(BranchStatus::Discarded),
        created_by: r.try_get("", "created_by")?,
        created_at: at("created_at")?,
        expires_at: at("expires_at")?,
        changes: Vec::new(),
        change_count: r.try_get("", "change_count")?,
    })
}

async fn one<C: ConnectionTrait>(db: &C, org_id: i64, id: Uuid) -> Result<BranchView> {
    let r = db
        .query_one_raw(stmt(
            &format!("{SELECT} WHERE b.org_id = $1 AND b.id = $2"),
            vec![org_id.into(), id.into()],
        ))
        .await?
        .ok_or(OntologyError::NotFound)?;
    view_of(&r)
}

fn open(v: &BranchView, want: BranchStatus) -> Result<()> {
    match v.status == want {
        true => Ok(()),
        false => Err(OntologyError::BranchClosed {
            status: v.status.as_str(),
        }),
    }
}

/// The changes of `id`, `only` live ones or all but the replaced ones, in the order made.
async fn stored<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    id: Uuid,
    only_live: bool,
) -> Result<Vec<Stored>> {
    let which = match only_live {
        true => LIVE,
        false => "status <> 'superseded'",
    };
    let rows = db
        .query_all_raw(stmt(
            &format!(
                "SELECT id, type_key, vals, status, base_version, created_at FROM proposals \
                 WHERE org_id = $1 AND branch_id = $2 AND {which} ORDER BY created_at, id"
            ),
            vec![org_id.into(), id.into()],
        ))
        .await?;
    rows.iter()
        .map(|r| {
            let vals: Value = r.try_get("", "vals")?;
            let status: String = r.try_get("", "status")?;
            Ok(Stored {
                id: r.try_get("", "id")?,
                kind: vals
                    .get("kind")
                    .and_then(Value::as_str)
                    .and_then(BranchChangeKind::parse)
                    .ok_or(OntologyError::NotFound)?,
                key: r.try_get("", "type_key")?,
                def: vals.get("def").cloned().unwrap_or_default(),
                status: ProposalStatus::parse(&status).unwrap_or_default(),
                base_version: r
                    .try_get::<Option<i32>>("", "base_version")?
                    .unwrap_or_default()
                    .into(),
                created_at: r
                    .try_get::<sea_orm::prelude::DateTimeWithTimeZone>("", "created_at")?
                    .to_rfc3339(),
            })
        })
        .collect()
}

/// The version of what a change changes, 0 when there is none.
async fn current<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    kind: BranchChangeKind,
    key: &str,
) -> Result<i64> {
    let sql = match kind {
        BranchChangeKind::Type => {
            "SELECT current_version::bigint AS v FROM object_types WHERE org_id = $1 AND key = $2"
        }
        BranchChangeKind::LinkType => {
            "SELECT version::bigint AS v FROM link_types WHERE org_id = $1 AND key = $2"
        }
        BranchChangeKind::Flow => {
            "SELECT coalesce(max(v.version_number), 0)::bigint AS v FROM flows f \
             JOIN flow_versions v ON v.flow_id = f.id \
             WHERE f.org_id = $1 AND f.id::text = $2"
        }
        BranchChangeKind::App => {
            "SELECT version::bigint AS v FROM apps WHERE org_id = $1 AND id::text = $2"
        }
    };
    let row = db
        .query_one_raw(stmt(sql, vec![org_id.into(), key.into()]))
        .await?;
    Ok(row
        .and_then(|r| r.try_get::<Option<i64>>("", "v").ok().flatten())
        .unwrap_or_default())
}

/// What the merge shows again of a definition after its commit.
enum Shown {
    Type(
        String,
        (pnex_core::ontology::ObjectTypeDef, Option<String>, bool),
    ),
    Link(String, LinkTypeInput, Option<String>),
    Nothing,
}

fn flow_error(e: FlowWriteError) -> OntologyError {
    use pnex_core::err_codes::{FIELD_INVALID, FIELD_REQUIRED};
    match e {
        FlowWriteError::NameRequired => invalid("def.name", FIELD_REQUIRED),
        FlowWriteError::NameTooLong => invalid("def.name", "max_length:200"),
        FlowWriteError::Conflict { current, .. } => OntologyError::VersionConflict {
            current: current as i32,
        },
        FlowWriteError::Db => OntologyError::Db(sea_orm::DbErr::Custom("flow write".into())),
        // shortcut: the violations of the graph are not listed; the flow editor shows them
        // when the graph is opened there.
        FlowWriteError::Violations(_)
        | FlowWriteError::DeviceUnknown
        | FlowWriteError::Secret(_)
        | FlowWriteError::Deployed => invalid("def.graph", FIELD_INVALID),
    }
}

fn app_error(e: AppError) -> OntologyError {
    use pnex_core::err_codes::{FIELD_INVALID, FIELD_OUT_OF_SCOPE};
    match e {
        AppError::Fields(f) => match f.into_iter().next() {
            Some((field, token)) => invalid(format!("def.{field}"), token),
            None => invalid("def", FIELD_INVALID),
        },
        AppError::NotFound => OntologyError::NotFound,
        AppError::VersionConflict { current } => OntologyError::VersionConflict { current },
        AppError::Violations(_) => invalid("def.screens", FIELD_INVALID),
        AppError::OutOfScope => invalid("def.actions", FIELD_OUT_OF_SCOPE),
        AppError::Query(e) => e,
        AppError::Db(e) => e.into(),
    }
}

/// Writes one change on `db`, on top of version `expected` of what it changes, with the
/// checks of the route that writes it.
async fn apply<C: ConnectionTrait + TransactionTrait>(
    db: &C,
    org_id: i64,
    actor: &Actor,
    st: &Stored,
    expected: i64,
) -> Result<Shown> {
    let prov = Provenance {
        source_ref: format!("proposal:{}", st.id),
        approved_by: actor.user_id,
        approved_at: Some(chrono::Utc::now().to_rfc3339()),
        ..Default::default()
    };
    let wrong = |f: &str| invalid(f, pnex_core::err_codes::FIELD_INVALID);
    match st.kind {
        BranchChangeKind::Type => {
            let input = types::input_of(db, org_id, &st.key, st.def.clone()).await?;
            if input.def.key != st.key {
                return Err(wrong("def.key"));
            }
            types::check_performers(db, org_id, actor.performer, &input.def).await?;
            if !schema(db, org_id).await?.knows(&st.key) {
                types::check_by_hand(&input.def, None)?;
                types::create(db, org_id, &prov, &input.def, None).await?;
                return Ok(Shown::Nothing);
            }
            if !input.conversions.is_empty() {
                if let Some(l) = super::type_plan::locks(db, org_id).await?.remove(&st.key) {
                    return Err(OntologyError::TypeLocked {
                        types: vec![pnex_core::ontology::type_plan::LockedType {
                            type_key: st.key.clone(),
                            reason: l.reason,
                        }],
                    });
                }
            }
            super::type_plan::check_life(db, org_id, &st.key, &input).await?;
            let input = ObjectTypeInput {
                expected_version: Some(expected as i32),
                plan: None,
                ..input
            };
            let written = types::write_in(db, org_id, &st.key, &prov, &input, None).await?;
            Ok(Shown::Type(st.key.clone(), written))
        }
        BranchChangeKind::LinkType => {
            let input = link_types::input_of(db, org_id, &st.key, st.def.clone()).await?;
            if input.def.key != st.key {
                return Err(wrong("def.key"));
            }
            if schema(db, org_id).await?.link_type(&st.key).is_none() {
                link_types::create(db, org_id, &input.def, None).await?;
                return Ok(Shown::Nothing);
            }
            let input = LinkTypeInput {
                expected_version: Some(expected as i32),
                ..input
            };
            let row = link_types::write_in(db, org_id, &st.key, &prov.source_ref, &input).await?;
            Ok(Shown::Link(st.key.clone(), input, row.pack_key))
        }
        BranchChangeKind::Flow => {
            let flow_id: i64 = st.key.parse().map_err(|_| wrong("key"))?;
            let flow = flows::Entity::find_by_id(flow_id)
                .filter(flows::Column::OrgId.eq(org_id))
                .one(db)
                .await?
                .ok_or(OntologyError::NotFound)?;
            let graph = serde_json::from_value(st.def.get("graph").cloned().unwrap_or_default())
                .map_err(|_| wrong("def.graph"))?;
            let name = st
                .def
                .get("name")
                .and_then(Value::as_str)
                .map(str::to_string);
            // A secret is chosen from the vault: a value typed into a branch is refused.
            let by = crate::services::secrets::flow::GraphWriter {
                ring: None,
                user_id: actor.user_id,
                can_write_secrets: false,
            };
            let note = Some(format!("branch change {}", st.id));
            crate::services::flow::append_version_with(
                db, &flow, expected, &graph, name, &prov, note, &by, false,
            )
            .await
            .map_err(flow_error)?;
            Ok(Shown::Nothing)
        }
        BranchChangeKind::App => {
            let id = Uuid::parse_str(&st.key).map_err(|_| wrong("key"))?;
            let mut input: pnex_core::apps::AppInput =
                serde_json::from_value(st.def.clone()).map_err(|_| wrong("def"))?;
            input.expected_version = Some(expected as i32);
            crate::services::apps::update(db, org_id, id, &input)
                .await
                .map_err(app_error)?;
            Ok(Shown::Nothing)
        }
    }
}

/// Replays `changes` on `db`, each over the version it finds.
async fn replay<C: ConnectionTrait + TransactionTrait>(
    db: &C,
    org_id: i64,
    actor: &Actor,
    changes: &[Stored],
) -> Result<()> {
    for st in changes {
        let expected = current(db, org_id, st.kind, &st.key).await?;
        apply(db, org_id, actor, st, expected).await?;
    }
    Ok(())
}

/// Replays the branch `id` on `txn` when it is not merged yet: a scenario plays over it.
pub(super) async fn replay_open<C: ConnectionTrait + TransactionTrait>(
    txn: &C,
    org_id: i64,
    actor: &Actor,
    id: Uuid,
) -> Result<()> {
    if one(txn, org_id, id).await?.status == BranchStatus::Merged {
        return Ok(());
    }
    let held = stored(txn, org_id, id, true).await?;
    replay(txn, org_id, actor, &held).await
}

/// The graph of flow `flow_id` as the open branch `id` leaves it: its last version once the
/// changes of the branch are replayed (D1449).
pub(super) async fn flow_graph(
    db: &DatabaseConnection,
    org_id: i64,
    actor: &Actor,
    id: Option<Uuid>,
    flow_id: i64,
) -> Result<Value> {
    let held = match id {
        Some(b) if !merged(db, org_id, b).await? => stored(db, org_id, b, true).await?,
        _ => Vec::new(),
    };
    inside(db, org_id, actor, &held, async |txn| {
        txn.query_one_raw(stmt(
            "SELECT v.graph FROM flows f JOIN flow_versions v ON v.flow_id = f.id \
             WHERE f.org_id = $1 AND f.id = $2 ORDER BY v.version_number DESC LIMIT 1",
            vec![org_id.into(), flow_id.into()],
        ))
        .await?
        .map(|r| r.try_get::<Value>("", "graph"))
        .transpose()?
        .ok_or(OntologyError::NotFound)
    })
    .await
}

/// Whether the branch `id` is merged: a scenario over it merges only then.
pub(super) async fn merged<C: ConnectionTrait>(db: &C, org_id: i64, id: Uuid) -> Result<bool> {
    Ok(one(db, org_id, id).await?.status == BranchStatus::Merged)
}

/// Runs `then` on the definitions as `changes` leave them, then throws everything away.
async fn inside<T>(
    db: &DatabaseConnection,
    org_id: i64,
    actor: &Actor,
    changes: &[Stored],
    then: impl AsyncFnOnce(&sea_orm::DatabaseTransaction) -> Result<T>,
) -> Result<T> {
    changes::discarded(async {
        let txn = db.begin().await?;
        replay(&txn, org_id, actor, changes).await?;
        let out = then(&txn).await;
        txn.rollback().await?;
        out
    })
    .await
}

fn person(actor: &Actor) -> Result<()> {
    match actor.performer {
        Some(Performer::Human) => Ok(()),
        _ => Err(OntologyError::WriteForbidden),
    }
}

pub async fn create(
    db: &DatabaseConnection,
    org_id: i64,
    actor: &Actor,
    input: &BranchInput,
) -> Result<BranchView> {
    person(actor)?;
    let name = input.check().map_err(|(f, t)| invalid(f, t))?;
    let id = Uuid::new_v4();
    db.execute_raw(stmt(
        "INSERT INTO branches (id, org_id, name, created_by, expires_at) \
         VALUES ($1, $2, $3, $4, now() + make_interval(days => $5))",
        vec![
            id.into(),
            org_id.into(),
            name.into(),
            actor.user_id.into(),
            (BRANCH_DAYS as i32).into(),
        ],
    ))
    .await?;
    get(db, org_id, id).await
}

pub async fn list(db: &DatabaseConnection, org_id: i64) -> Result<Vec<BranchView>> {
    let rows = db
        .query_all_raw(stmt(
            &format!("{SELECT} WHERE b.org_id = $1 ORDER BY b.created_at DESC LIMIT $2"),
            vec![org_id.into(), LIST_MAX.into()],
        ))
        .await?;
    rows.iter().map(view_of).collect()
}

/// The branch with its changes, each with the version it was made on and the one now.
pub async fn get(db: &DatabaseConnection, org_id: i64, id: Uuid) -> Result<BranchView> {
    let mut v = one(db, org_id, id).await?;
    for st in stored(db, org_id, id, false).await? {
        v.changes.push(BranchChange {
            id: st.id.to_string(),
            current_version: current(db, org_id, st.kind, &st.key).await?,
            kind: st.kind,
            key: st.key,
            def: st.def,
            status: st.status,
            base_version: st.base_version,
            created_at: st.created_at,
        });
    }
    Ok(v)
}

/// Changes one definition in an open branch; a change of the same definition replaces the
/// previous one. The branch must still play from start to end with it. The assistant may
/// draft a change too: only a person submits and merges (D1449).
pub async fn change(
    db: &DatabaseConnection,
    org_id: i64,
    actor: &Actor,
    id: Uuid,
    input: &BranchChangeInput,
) -> Result<BranchView> {
    let origin = match actor.performer {
        Some(Performer::Human) => format!("manual:{}", actor.user_id.unwrap_or_default()),
        Some(Performer::Agent) if actor.source_ref.starts_with("assistant:") => {
            actor.source_ref.clone()
        }
        _ => return Err(OntologyError::WriteForbidden),
    };
    open(&one(db, org_id, id).await?, BranchStatus::Open)?;
    let key = input.key.trim().to_string();
    if key.is_empty() {
        return Err(invalid("key", pnex_core::err_codes::FIELD_REQUIRED));
    }
    let same = |st: &Stored| st.kind == input.kind && st.key == key;
    let mut held: Vec<Stored> = stored(db, org_id, id, true).await?;
    let replaced: Vec<Uuid> = held.iter().filter(|s| same(s)).map(|s| s.id).collect();
    held.retain(|s| !same(s));
    if held.len() >= CHANGES_MAX {
        return Err(OntologyError::BranchFull { cap: CHANGES_MAX });
    }
    let change = Uuid::new_v4();
    let new = Stored {
        id: change,
        kind: input.kind,
        key: key.clone(),
        def: input.def.clone(),
        status: ProposalStatus::Draft,
        base_version: 0,
        created_at: String::new(),
    };
    inside(db, org_id, actor, &held, async |txn| {
        let expected = current(txn, org_id, new.kind, &new.key).await?;
        apply(txn, org_id, actor, &new, expected).await.map(drop)
    })
    .await?;
    let base = current(db, org_id, input.kind, &key).await?;
    let values = serde_json::json!({
        "kind": input.kind.as_str(), "def": input.def, "branch": id.to_string(),
    });
    let txn = db.begin().await?;
    for old in replaced {
        txn.execute_raw(stmt(
            "UPDATE proposals SET status = 'superseded' WHERE org_id = $1 AND id = $2",
            vec![org_id.into(), old.into()],
        ))
        .await?;
    }
    txn.execute_raw(stmt(
        "INSERT INTO proposals (id, org_id, kind, type_key, title, vals, base_version, origin, \
           slot, fingerprint, status, branch_id, author_id, target_id) \
         VALUES ($1, $2, 'branch_change', $3, $4, $5, $6, $7, $8, $8, 'draft', $9, $10, \
           $9::text)",
        vec![
            change.into(),
            org_id.into(),
            key.clone().into(),
            format!("{} · {key}", input.kind.as_str()).into(),
            values.into(),
            (base as i32).into(),
            origin.into(),
            format!("branch:{id}:{change}").into(),
            id.into(),
            actor.user_id.into(),
        ],
    ))
    .await?;
    txn.commit().await?;
    get(db, org_id, id).await
}

/// Takes one change out of an open branch; the later ones are read again without it.
pub async fn remove(db: &DatabaseConnection, org_id: i64, id: Uuid, change: Uuid) -> Result<()> {
    open(&one(db, org_id, id).await?, BranchStatus::Open)?;
    let done = db
        .execute_raw(stmt(
            "DELETE FROM proposals WHERE org_id = $1 AND branch_id = $2 AND id = $3",
            vec![org_id.into(), id.into(), change.into()],
        ))
        .await?;
    match done.rows_affected() {
        0 => Err(OntologyError::NotFound),
        _ => Ok(()),
    }
}

/// The object types as the branch leaves them.
pub async fn types(
    db: &DatabaseConnection,
    org_id: i64,
    actor: &Actor,
    id: Uuid,
) -> Result<Vec<ObjectTypeView>> {
    one(db, org_id, id).await?;
    let held = stored(db, org_id, id, true).await?;
    inside(db, org_id, actor, &held, async |txn| {
        types::list(txn, org_id).await
    })
    .await
}

/// Throws a branch away: its changes leave the inbox.
pub async fn discard(db: &DatabaseConnection, org_id: i64, id: Uuid) -> Result<()> {
    let v = one(db, org_id, id).await?;
    if !matches!(v.status, BranchStatus::Open | BranchStatus::Submitted) {
        return Err(OntologyError::BranchClosed {
            status: v.status.as_str(),
        });
    }
    let txn = db.begin().await?;
    txn.execute_raw(stmt(
        "UPDATE proposals SET status = 'superseded' \
         WHERE org_id = $1 AND branch_id = $2 AND status IN ('draft', 'proposed')",
        vec![org_id.into(), id.into()],
    ))
    .await?;
    txn.execute_raw(stmt(
        "UPDATE branches SET status = 'discarded' WHERE org_id = $1 AND id = $2",
        vec![org_id.into(), id.into()],
    ))
    .await?;
    txn.commit().await?;
    Ok(())
}

/// Asks for the agreements: each change goes to the inbox, decided alone (D1449). The
/// branch must still play from start to end.
pub async fn submit(
    db: &DatabaseConnection,
    org_id: i64,
    actor: &Actor,
    id: Uuid,
) -> Result<BranchView> {
    person(actor)?;
    open(&one(db, org_id, id).await?, BranchStatus::Open)?;
    let held = stored(db, org_id, id, true).await?;
    if held.is_empty() {
        return Err(invalid("changes", pnex_core::err_codes::FIELD_REQUIRED));
    }
    inside(db, org_id, actor, &held, async |_| Ok(())).await?;
    let txn = db.begin().await?;
    txn.execute_raw(stmt(
        "UPDATE proposals SET status = 'proposed', created_at = now() \
         WHERE org_id = $1 AND branch_id = $2 AND status = 'draft'",
        vec![org_id.into(), id.into()],
    ))
    .await?;
    txn.execute_raw(stmt(
        "UPDATE branches SET status = 'submitted' WHERE org_id = $1 AND id = $2",
        vec![org_id.into(), id.into()],
    ))
    .await?;
    txn.commit().await?;
    get(db, org_id, id).await
}

/// The branch goes back to its author: every change waits for a new agreement.
async fn back_to_open<C: ConnectionTrait>(db: &C, org_id: i64, id: Uuid) -> Result<()> {
    db.execute_raw(stmt(
        "UPDATE proposals SET status = 'draft', decided_by = NULL, decided_at = NULL \
         WHERE org_id = $1 AND branch_id = $2 AND status IN ('proposed', 'accepted')",
        vec![org_id.into(), id.into()],
    ))
    .await?;
    db.execute_raw(stmt(
        "UPDATE branches SET status = 'open' WHERE org_id = $1 AND id = $2",
        vec![org_id.into(), id.into()],
    ))
    .await?;
    Ok(())
}

/// Takes a submitted branch back to correct it.
pub async fn reopen(db: &DatabaseConnection, org_id: i64, id: Uuid) -> Result<BranchView> {
    open(&one(db, org_id, id).await?, BranchStatus::Submitted)?;
    let txn = db.begin().await?;
    back_to_open(&txn, org_id, id).await?;
    txn.commit().await?;
    get(db, org_id, id).await
}

/// The branch and kind of a `branch_change` proposal, while its branch waits.
pub async fn of_change(
    db: &DatabaseConnection,
    org_id: i64,
    proposal: Uuid,
) -> Result<(Uuid, BranchChangeKind)> {
    let r = db
        .query_one_raw(stmt(
            "SELECT branch_id, vals->>'kind' AS kind FROM proposals \
             WHERE org_id = $1 AND id = $2 AND kind = 'branch_change'",
            vec![org_id.into(), proposal.into()],
        ))
        .await?
        .ok_or(OntologyError::NotFound)?;
    let branch: Uuid = r.try_get("", "branch_id")?;
    let kind: String = r.try_get("", "kind")?;
    open(&one(db, org_id, branch).await?, BranchStatus::Submitted)?;
    Ok((
        branch,
        BranchChangeKind::parse(&kind).ok_or(OntologyError::NotFound)?,
    ))
}

/// A person agrees to one change: nothing is written before the merge.
pub async fn approve(
    db: &DatabaseConnection,
    org_id: i64,
    actor: &Actor,
    proposal: Uuid,
    reason: Option<String>,
) -> Result<()> {
    person(actor)?;
    of_change(db, org_id, proposal).await?;
    proposals::accept_open(db, org_id, actor, proposal, "approved", reason, None).await
}

/// A change was refused (its reason kept): the branch goes back to its author.
pub async fn refused(db: &DatabaseConnection, org_id: i64, branch: Uuid) -> Result<()> {
    let txn = db.begin().await?;
    back_to_open(&txn, org_id, branch).await?;
    txn.commit().await?;
    Ok(())
}

/// The kinds of the live changes of a branch: who merges needs the right to write each.
pub async fn kinds(
    db: &DatabaseConnection,
    org_id: i64,
    id: Uuid,
) -> Result<Vec<BranchChangeKind>> {
    let mut out: Vec<BranchChangeKind> = stored(db, org_id, id, true)
        .await?
        .into_iter()
        .map(|s| s.kind)
        .collect();
    out.sort_by_key(|k| k.as_str());
    out.dedup();
    Ok(out)
}

/// A person merges a branch whose changes are all accepted: every change is applied in
/// order, in one transaction. A change in conflict keeps the version `keep` names.
pub async fn merge(
    db: &DatabaseConnection,
    org_id: i64,
    actor: &Actor,
    id: Uuid,
    keep: &BranchMergeInput,
) -> Result<BranchView> {
    person(actor)?;
    let v = get(db, org_id, id).await?;
    open(&v, BranchStatus::Submitted)?;
    let waiting: Vec<String> = v
        .changes
        .iter()
        .filter(|c| c.status != ProposalStatus::Accepted && c.status != ProposalStatus::Rejected)
        .map(|c| c.id.clone())
        .collect();
    if !waiting.is_empty() {
        return Err(OntologyError::BranchWaiting { changes: waiting });
    }
    let live: Vec<BranchChange> = v
        .changes
        .into_iter()
        .filter(|c| c.status == ProposalStatus::Accepted)
        .collect();
    let left = unresolved(&live, keep);
    if !left.is_empty() {
        return Err(OntologyError::BranchConflict { changes: left });
    }
    let held = stored(db, org_id, id, true).await?;
    let shown = changes::held(async {
        let txn = db.begin().await?;
        let mut shown = Vec::new();
        for st in &held {
            let choice = keep.keep.get(&st.id.to_string()).copied();
            let expected = match choice {
                Some(Keep::Main) => {
                    txn.execute_raw(stmt(
                        "UPDATE proposals SET status = 'superseded' WHERE org_id = $1 AND id = $2",
                        vec![org_id.into(), st.id.into()],
                    ))
                    .await?;
                    continue;
                }
                Some(Keep::Branch) => current(&txn, org_id, st.kind, &st.key).await?,
                None => st.base_version,
            };
            shown.push(apply(&txn, org_id, actor, st, expected).await?);
        }
        txn.execute_raw(stmt(
            "UPDATE branches SET status = 'merged' WHERE org_id = $1 AND id = $2",
            vec![org_id.into(), id.into()],
        ))
        .await?;
        txn.commit().await?;
        Ok::<_, OntologyError>(shown)
    })
    .await?;
    // After the commit: what a pack shows follows each definition.
    for s in shown {
        match s {
            Shown::Type(key, written) => types::shown(db, org_id, &key, &written).await?,
            Shown::Link(key, input, pack) => {
                link_types::shown(db, org_id, &key, &input, pack.as_deref()).await?
            }
            Shown::Nothing => {}
        }
    }
    get(db, org_id, id).await
}
