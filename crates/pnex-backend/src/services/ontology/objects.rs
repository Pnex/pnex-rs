//! Objects (D177): org-type objects live entirely in `objects`; system
//! objects have their identity row (written by triggers) and carry the
//! org's extra properties there (D176), their native content staying in
//! place. Every write is validated against the current type definition,
//! locked by the type's write role (D188) and journaled (D184).

use std::collections::HashMap;

use pnex_core::err_codes::{FIELD_INVALID, FIELD_MAX_LENGTH, FIELD_REQUIRED};
use pnex_core::ontology::api::{GeoPosition, ObjectInput, ObjectView, TITLE_MAX};
use pnex_core::ontology::proposal::{ApprovalStep, Assignee, AssigneeKind, Routing};
use pnex_core::ontology::schema::check_values;
use pnex_core::ontology::{
    ObjectTypeDef, PropertyKind, CASE_CONCLUDED, CASE_CONCLUSION_PAGE, CASE_STATUS, KIND_CASE,
};
use sea_orm::sea_query::Expr;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectionTrait, DatabaseConnection, EntityTrait, QueryFilter,
    Set,
};
use serde_json::{Map, Value};
use uuid::Uuid;

use super::changes::{self, Change};
use super::{role_allows, schema, Actor, OntologyError, OrgSchema, Result};
use crate::models::_entities::objects;

pub fn view(o: &objects::Model, s: &OrgSchema) -> ObjectView {
    ObjectView {
        id: o.id.to_string(),
        type_key: o.type_key.clone(),
        title: o.title.clone(),
        native_id: o.native_id.clone(),
        system: s.object_type(&o.type_key).is_some_and(|t| t.native()),
        properties: o.properties.as_object().cloned().unwrap_or_default(),
        type_version: o.type_version,
        version: o.version,
        source_ref: o.source_ref.clone(),
        valid_from: o.valid_from.to_rfc3339(),
        valid_to: o.valid_to.map(|t| t.to_rfc3339()),
        created_at: o.created_at.to_rfc3339(),
        updated_at: o.updated_at.to_rfc3339(),
        redacted: Vec::new(),
        erased_at: o.erased_at.map(|t| t.to_rfc3339()),
        properties_as_of: None,
        position: None,
        derived: Default::default(),
        composed: Vec::new(),
    }
}

/// Gives the points of interest among `views` their position today.
pub async fn join_positions(
    db: &DatabaseConnection,
    org_id: i64,
    views: &mut [&mut ObjectView],
) -> Result<()> {
    use crate::models::_entities::map_pins;
    use sea_orm::prelude::Decimal;
    let ids: Vec<Uuid> = views
        .iter()
        .filter(|v| v.type_key == pnex_core::resources::KIND_MAP_PIN)
        .filter_map(|v| Uuid::parse_str(&v.native_id).ok())
        .collect();
    if ids.is_empty() {
        return Ok(());
    }
    let f = |d: Option<Decimal>| d?.to_string().parse::<f64>().ok();
    let at: HashMap<String, GeoPosition> = map_pins::Entity::find()
        .filter(map_pins::Column::OrgId.eq(org_id))
        .filter(map_pins::Column::Id.is_in(ids))
        .all(db)
        .await?
        .into_iter()
        .filter_map(|p| {
            let (latitude, longitude) = (f(p.latitude)?, f(p.longitude)?);
            Some((
                p.id.to_string(),
                GeoPosition {
                    latitude,
                    longitude,
                },
            ))
        })
        .collect();
    for v in views
        .iter_mut()
        .filter(|v| v.type_key == pnex_core::resources::KIND_MAP_PIN)
    {
        v.position = at.get(&v.native_id).copied();
    }
    Ok(())
}

/// An object of the org by id (archived included).
pub async fn find<C: ConnectionTrait>(db: &C, org_id: i64, id: Uuid) -> Result<objects::Model> {
    objects::Entity::find_by_id(id)
        .filter(objects::Column::OrgId.eq(org_id))
        .one(db)
        .await?
        .ok_or(OntologyError::NotFound)
}

/// The identity of a system or org object addressed the D42 way.
pub async fn find_by_native<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    type_key: &str,
    native_id: &str,
) -> Result<objects::Model> {
    objects::Entity::find()
        .filter(objects::Column::OrgId.eq(org_id))
        .filter(objects::Column::TypeKey.eq(type_key))
        .filter(objects::Column::NativeId.eq(native_id))
        .one(db)
        .await?
        .ok_or(OntologyError::NotFound)
}

pub async fn get<C: ConnectionTrait>(db: &C, org_id: i64, id: Uuid) -> Result<ObjectView> {
    let s = schema(db, org_id).await?;
    Ok(view(&find(db, org_id, id).await?, &s))
}

/// Whether the title and properties read at `at` are exact (D900): a
/// recorded state at or before `at`, or no change since `at` at all.
pub async fn properties_as_of<C: ConnectionTrait>(
    db: &C,
    ids: &[Uuid],
    at: sea_orm::prelude::DateTimeWithTimeZone,
) -> Result<HashMap<Uuid, &'static str>> {
    let rows = db
        .query_all_raw(sea_orm::Statement::from_sql_and_values(
            sea_orm::DatabaseBackend::Postgres,
            "SELECT o.id, (EXISTS (SELECT 1 FROM object_versions w WHERE w.object_id = o.id AND w.at <= $2) \
               OR (NOT EXISTS (SELECT 1 FROM object_versions w WHERE w.object_id = o.id AND w.at > $2) \
                   AND o.updated_at <= $2)) AS exact \
             FROM objects o WHERE o.id = ANY($1)",
            vec![ids.to_vec().into(), at.into()],
        ))
        .await?;
    Ok(rows
        .iter()
        .filter_map(|r| {
            let id: Uuid = r.try_get("", "id").ok()?;
            let exact: bool = r.try_get("", "exact").ok()?;
            Some((id, if exact { "exact" } else { "unknown" }))
        })
        .collect())
}

/// An object as known at `at` (D900): its recorded state at that instant,
/// `NotFound` when its own `known_at` is later.
pub async fn get_as_of(
    db: &DatabaseConnection,
    org_id: i64,
    id: Uuid,
    at: sea_orm::prelude::DateTimeWithTimeZone,
) -> Result<ObjectView> {
    let s = schema(db, org_id).await?;
    let mut o = find(db, org_id, id).await?;
    let version = db
        .query_one_raw(sea_orm::Statement::from_sql_and_values(
            sea_orm::DatabaseBackend::Postgres,
            "SELECT title, properties FROM object_versions \
             WHERE object_id = $1 AND at <= $2 ORDER BY at DESC LIMIT 1",
            vec![id.into(), at.into()],
        ))
        .await?;
    if let Some(v) = version {
        o.title = v.try_get("", "title")?;
        o.properties = v.try_get("", "properties")?;
    }
    let known_key = s
        .object_type(&o.type_key)
        .map_or(pnex_core::ontology::DEFAULT_KNOWN_AT, |t| t.known_at_key());
    let known_at = o
        .properties
        .get(known_key)
        .and_then(Value::as_str)
        .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok());
    if known_at.is_some_and(|k| k > at) || o.valid_to.is_some_and(|t| t <= at) {
        return Err(OntologyError::NotFound);
    }
    let mut v = view(&o, &s);
    v.properties_as_of = properties_as_of(db, &[id], at)
        .await?
        .get(&id)
        .map(|f| f.to_string());
    Ok(v)
}

fn check_title(title: &str) -> Result<String> {
    let t = title.trim();
    if t.is_empty() {
        return Err(super::invalid("title", FIELD_REQUIRED));
    }
    if t.chars().count() > TITLE_MAX {
        return Err(super::invalid(
            "title",
            format!("{FIELD_MAX_LENGTH}:{TITLE_MAX}"),
        ));
    }
    Ok(t.to_string())
}

/// Validates the property document, then that every `ref` names a live
/// object of the expected type in the org (R1: never another org's).
pub(super) async fn check_properties<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    def: &ObjectTypeDef,
    props: &Map<String, Value>,
) -> Result<Map<String, Value>> {
    let out = check_values(&def.properties, props)?;
    for p in &def.properties {
        let PropertyKind::Ref { to_type } = &p.kind else {
            continue;
        };
        let Some(id) = out.get(&p.key).and_then(Value::as_str) else {
            continue;
        };
        let ok = match Uuid::parse_str(id) {
            Ok(id) => find(db, org_id, id)
                .await
                .is_ok_and(|o| &o.type_key == to_type && o.valid_to.is_none()),
            Err(_) => false,
        };
        if !ok {
            return Err(super::invalid(p.key.clone(), FIELD_INVALID));
        }
    }
    Ok(out)
}

/// D302: a unique property names at most one live object per org × type
/// × value; `except` is the object being updated.
// shortcut: checked before the write, not by an index: two concurrent
// writers of the same new key can both pass; imports serialize per org.
pub(super) async fn check_unique<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    def: &ObjectTypeDef,
    props: &Map<String, Value>,
    except: Option<Uuid>,
) -> Result<()> {
    for p in def.properties.iter().filter(|p| p.unique) {
        if find_by_natural_key(db, org_id, def, p, props)
            .await?
            .is_some_and(|o| Some(o.id) != except)
        {
            return Err(super::invalid(p.key.clone(), "duplicate"));
        }
    }
    Ok(())
}

/// The live object of `def` holding the natural key of its unique property
/// `p` in `props` (checked values): the value of `p` and of its
/// `unique_with` properties. `None` when `props` lacks a part.
pub async fn find_by_natural_key<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    def: &ObjectTypeDef,
    p: &pnex_core::ontology::PropertyDef,
    props: &Map<String, Value>,
) -> Result<Option<objects::Model>> {
    let Some(v) = props.get(&p.key) else {
        return Ok(None);
    };
    let Some(expr) = pnex_core::ontology::schema::natural_key_sql(p) else {
        return find_by_key(db, org_id, &def.key, &p.key, v).await;
    };
    let Some(text) = pnex_core::ontology::schema::natural_key(p, props) else {
        return Ok(None);
    };
    // Containment of every part uses the GIN index; the expression keeps it exact.
    let parts: Map<String, Value> = std::iter::once(&p.key)
        .chain(&p.unique_with)
        .filter_map(|k| Some((k.clone(), props.get(k)?.clone())))
        .collect();
    Ok(objects::Entity::find()
        .filter(objects::Column::OrgId.eq(org_id))
        .filter(objects::Column::TypeKey.eq(def.key.as_str()))
        .filter(objects::Column::ValidTo.is_null())
        .filter(Expr::cust_with_values(
            "properties @> $1",
            [Value::Object(parts)],
        ))
        .filter(Expr::cust_with_values(format!("{expr} = $1"), [text]))
        .one(db)
        .await?)
}

/// The live object of `type_key` whose unique property `key` is `value`.
pub async fn find_by_key<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    type_key: &str,
    key: &str,
    value: &Value,
) -> Result<Option<objects::Model>> {
    let text = match value {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    // Containment uses the GIN index (`->>` alone scans every object of the
    // type); the string and the scalar spelling of the text are both tried,
    // `->>` keeps the match exact.
    let as_string = serde_json::json!({ key: text });
    let as_scalar = match serde_json::from_str::<Value>(&text) {
        Ok(v @ (Value::Number(_) | Value::Bool(_))) => serde_json::json!({ key: v }),
        _ => as_string.clone(),
    };
    Ok(objects::Entity::find()
        .filter(objects::Column::OrgId.eq(org_id))
        .filter(objects::Column::TypeKey.eq(type_key))
        .filter(objects::Column::ValidTo.is_null())
        .filter(Expr::cust_with_values(
            "(properties @> $1 OR properties @> $2)",
            [as_string, as_scalar],
        ))
        .filter(Expr::cust_with_values(
            "properties ->> $1 = $2",
            [key.to_string(), text],
        ))
        .one(db)
        .await?)
}

/// Investigation pack (cases.md K7): `claim.status = corroborated` needs
/// at least two `sourced_by` pieces of distinct origins (a piece's source
/// URL, else the object it wraps, else the piece itself), unless a
/// `corroboration_note` justifies the exception (K7: the rule can be
/// overridden, never silently).
async fn check_claim<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    def: &ObjectTypeDef,
    claim: Option<Uuid>,
    props: &Map<String, Value>,
) -> Result<()> {
    if !is_claim(def) || props.get("status").and_then(Value::as_str) != Some(CORROBORATED) {
        return Ok(());
    }
    let Some(claim) = claim else {
        return match claim_note(props) {
            Some(_) => Ok(()),
            None => Err(OntologyError::ClaimUnsourced),
        };
    };
    let row = db
        .query_one_raw(sea_orm::Statement::from_sql_and_values(
            sea_orm::DatabaseBackend::Postgres,
            "SELECT count(DISTINCT coalesce(p.properties ->> 'source_url', w.target_object_id::text, p.id::text)) AS n \
             FROM resource_edges s JOIN objects p ON p.id = s.target_object_id \
             LEFT JOIN resource_edges w ON w.source_object_id = p.id AND w.relation = 'wraps' AND w.valid_to IS NULL \
             WHERE s.org_id = $1 AND s.relation = 'sourced_by' AND s.valid_to IS NULL \
               AND s.source_object_id = $2 AND p.valid_to IS NULL",
            [org_id.into(), claim.into()],
        ))
        .await?;
    let n: i64 = row.and_then(|r| r.try_get("", "n").ok()).unwrap_or(0);
    if n < 2 && claim_note(props).is_none() {
        return Err(OntologyError::ClaimUnsourced);
    }
    Ok(())
}

/// The written justification of a claim corroborated below two origins.
pub(crate) fn claim_note(props: &Map<String, Value>) -> Option<String> {
    props
        .get(CLAIM_NOTE)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
}

/// The type carrying the claim role (D441) keeps the corroboration rule.
fn is_claim(def: &ObjectTypeDef) -> bool {
    def.role.as_deref() == Some(pnex_core::ontology::roles::CLAIM)
}
const CLAIM_NOTE: &str = "corroboration_note";
const CORROBORATED: &str = "corroborated";

pub(super) fn require_role(def: &ObjectTypeDef, actor: &Actor) -> Result<()> {
    if role_allows(&actor.role, def.write_role) {
        Ok(())
    } else {
        Err(OntologyError::WriteForbidden)
    }
}

/// Creates an org-type object. System objects are created by their own
/// pages (device wizard, media upload…): the identity follows. Works
/// inside a transaction (the journal entry is queued at once).
/// The dates the server keeps for a property with a history (D723).
pub(super) fn stamp(
    def: &ObjectTypeDef,
    actor: &Actor,
    before: Option<&Map<String, Value>>,
    props: &mut Map<String, Value>,
) {
    let today = chrono::Utc::now().format("%Y-%m-%d").to_string();
    pnex_core::ontology::schema::stamp_history(
        &def.properties,
        before,
        props,
        actor.source_dates,
        &today,
    );
}

/// Checks the declared transitions of a change (proposals.md D1062): refused when no
/// transition goes there or it is made by someone else (D1411), forbidden without its
/// permission or role, and `TransitionNeedsApproval` when one asks for approvals, by its
/// pack or by the rule of the org (D1412): then nothing is written.
/// A blocked type takes no object, a blocked property no first value (D1447).
fn check_lifecycle(
    def: &ObjectTypeDef,
    old: Option<&Map<String, Value>>,
    props: &Map<String, Value>,
) -> Result<()> {
    use pnex_core::ontology::lifecycle::{check_write, Retired};
    check_write(def, old, props, chrono::Utc::now().date_naive()).map_err(|r| match r {
        Retired::Type(key) => OntologyError::Retired { kind: "type", key },
        Retired::Property(key) => OntologyError::Retired {
            kind: "property",
            key,
        },
    })
}

pub(super) fn check_transitions(
    s: &OrgSchema,
    def: &ObjectTypeDef,
    actor: &Actor,
    before: Option<&Map<String, Value>>,
    props: &Map<String, Value>,
) -> Result<()> {
    use super::TransitionRights as R;
    use crate::models::_entities::sea_orm_active_enums::OrgMemberRole;
    use pnex_core::ontology::schema::{check_transition, TransitionCheck, MANAGED_ROLES};
    if matches!(actor.transitions, R::Bypass) {
        return Ok(());
    }
    let rank = |r: &str| MANAGED_ROLES.iter().position(|m| *m == r);
    let (given, rights) = match &actor.transitions {
        R::Approved(given, rights) => (given.as_slice(), &**rights),
        rights => (&[][..], rights),
    };
    // The membership role: the grants' first role, else the actor's own.
    let own = match rights {
        R::Grants(g) => g.0.first().map(|r| r.key.clone()),
        _ => None,
    }
    .unwrap_or_else(|| {
        match actor.role {
            OrgMemberRole::Viewer => "viewer",
            OrgMemberRole::Member => "member",
            OrgMemberRole::Admin => "admin",
            OrgMemberRole::Owner => "owner",
        }
        .to_string()
    });
    let mut decision = None::<Routing>;
    let mut missing = false;
    for d in &def.properties {
        let old = before.and_then(|m| m.get(&d.key)).and_then(Value::as_str);
        let new = props.get(&d.key).and_then(Value::as_str);
        let t = match check_transition(d, old, new) {
            TransitionCheck::Free => continue,
            TransitionCheck::Allowed(t) => t,
            TransitionCheck::Refused => {
                return Err(OntologyError::TransitionRefused {
                    property: d.key.clone(),
                    from: old.unwrap_or_default().to_string(),
                    to: new.unwrap_or_default().to_string(),
                })
            }
        };
        let empty = |k: &String| match props.get(k) {
            None | Some(Value::Null) => true,
            Some(Value::String(v)) => v.trim().is_empty(),
            Some(_) => false,
        };
        if let Some(k) = t.requires.iter().find(|k| empty(k)) {
            return Err(super::invalid(k.clone(), FIELD_REQUIRED));
        }
        let by = t.by.filter(|by| {
            !by.accepts(actor.performer)
                || super::transition_rules::named_other(s, &def.key, actor, &d.key, t)
        });
        if let Some(by) = by {
            return Err(OntologyError::TransitionPerformer {
                property: d.key.clone(),
                to: new.unwrap_or_default().to_string(),
                by,
            });
        }
        let needed = match t.approval.is_empty() {
            true => super::transition_rules::needs(s, &def.key, actor, &d.key, t),
            false => Some(Routing {
                approval: t.approval.clone(),
                ..Default::default()
            }),
        };
        // The producer of a proposal may name its own steps: they never stand for those of
        // the pack or of the org, nor for a role.
        let approved = needed
            .as_ref()
            .is_some_and(|r| !r.approval.is_empty() && has_steps(given, &r.approval));
        missing |= needed.is_some() && !approved;
        add(&mut decision, needed);
        if approved {
            continue;
        }
        let role_ok = t.role.as_deref().is_none_or(|r| rank(&own) >= rank(r));
        let permission_ok = t.permission.as_deref().is_none_or(|p| match rights {
            R::Grants(g) => g.can(p),
            _ => crate::services::iam::Grants::managed(&actor.role).can(p),
        });
        if !(role_ok && permission_ok) {
            return Err(OntologyError::TransitionForbidden {
                property: d.key.clone(),
                to: new.unwrap_or_default().to_string(),
            });
        }
    }
    // One step missing asks for them all: the steps of a proposal are replaced as a whole.
    match decision.filter(|_| missing) {
        None => Ok(()),
        Some(routing) => Err(OntologyError::TransitionNeedsApproval {
            routing: Box::new(routing),
        }),
    }
}

fn member() -> ApprovalStep {
    ApprovalStep {
        who: Assignee {
            kind: AssigneeKind::Role,
            reference: "member".into(),
        },
        count: 1,
    }
}

/// Two steps in one change: the delays of the first, the approvals of both.
fn add(decision: &mut Option<Routing>, needed: Option<Routing>) {
    match (decision, needed) {
        (Some(all), Some(r)) => {
            // No step at all asks for one person: a validator agent alone is not enough.
            let person = all.approval.is_empty() || r.approval.is_empty();
            all.approval.extend(r.approval);
            // An agent reads first or not at all: a member stands for any other one.
            let first = all.approval.first().cloned();
            let mut i = 0;
            all.approval.retain_mut(|s| {
                i += 1;
                if i == 1 || s.who.kind != AssigneeKind::Agent {
                    return true;
                }
                let same = first.as_ref() == Some(&*s);
                *s = member();
                !same
            });
            if person && matches!(&all.approval[..], [s] if s.who.kind == AssigneeKind::Agent) {
                all.approval.push(member());
            }
        }
        (all @ None, r) => *all = r,
        _ => {}
    }
}

/// Whether `given` holds every step of `asked`, in their order.
fn has_steps(given: &[ApprovalStep], asked: &[ApprovalStep]) -> bool {
    let mut given = given.iter();
    // A member stands for a validator agent that could not decide (D1064).
    let instead =
        |g: &ApprovalStep, a: &ApprovalStep| a.who.kind == AssigneeKind::Agent && *g == member();
    asked.iter().all(|a| given.any(|g| g == a || instead(g, a)))
}

/// Writes the durable trace of each change of an enum property that declares
/// transitions (proposals.md D1065), in the transaction of the write. A pipeline's
/// change is traced too: its `source_ref` says the source affirmed it.
async fn trace_transitions<C: ConnectionTrait>(
    db: &C,
    def: &ObjectTypeDef,
    actor: &Actor,
    before: Option<&objects::Model>,
    after: &objects::Model,
) -> Result<()> {
    let proposal = actor
        .source_ref
        .strip_prefix("proposal:")
        .and_then(|p| Uuid::parse_str(p).ok());
    for d in def.properties.iter().filter(|d| !d.transitions.is_empty()) {
        let value = |m: Option<&objects::Model>| {
            m.and_then(|m| m.properties.get(&d.key))
                .and_then(Value::as_str)
                .map(String::from)
        };
        let (from, to) = (value(before), value(Some(after)));
        if from == to {
            continue;
        }
        db.execute_raw(sea_orm::Statement::from_sql_and_values(
            sea_orm::DatabaseBackend::Postgres,
            "INSERT INTO object_transition_trace (org_id, object_id, property, from_value, \
               to_value, user_id, source_ref, proposal_id) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
            [
                after.org_id.into(),
                after.id.into(),
                d.key.clone().into(),
                from.into(),
                to.into(),
                actor.user_id.into(),
                actor.source_ref.clone().into(),
                proposal.into(),
            ],
        ))
        .await?;
    }
    Ok(())
}

tokio::task_local! {
    static FIXED_ID: std::cell::Cell<Option<Uuid>>;
}

/// Runs `f` with the next object it creates under `id`: a flow trial step creates the same
/// object each time its scenario replays it, so the steps after it still find it (D1449).
pub async fn with_id<T>(id: Uuid, f: impl std::future::Future<Output = T>) -> T {
    FIXED_ID.scope(std::cell::Cell::new(Some(id)), f).await
}

pub async fn create<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    actor: &Actor,
    input: &ObjectInput,
) -> Result<ObjectView> {
    create_with(db, &schema(db, org_id).await?, org_id, actor, input).await
}

/// `create` on a schema already loaded (a bulk import loads it once).
pub async fn create_with<C: ConnectionTrait>(
    db: &C,
    s: &OrgSchema,
    org_id: i64,
    actor: &Actor,
    input: &ObjectInput,
) -> Result<ObjectView> {
    let Some(def) = s.object_type(&input.type_key) else {
        return Err(super::invalid("type_key", FIELD_INVALID));
    };
    if def.native() {
        return Err(OntologyError::SystemReadOnly);
    }
    require_role(def, actor)?;
    let title = check_title(&input.title)?;
    let mut props = check_properties(db, org_id, def, &input.properties).await?;
    stamp(def, actor, None, &mut props);
    check_transitions(s, def, actor, None, &props)?;
    check_lifecycle(def, None, &props)?;
    super::row_policies::check_write(db, org_id, actor, &def.key, &props).await?;
    check_unique(db, org_id, def, &props, None).await?;
    check_claim(db, org_id, def, None, &props).await?;
    let id = FIXED_ID
        .try_with(|f| f.take())
        .ok()
        .flatten()
        .unwrap_or_else(Uuid::new_v4);
    let row = objects::ActiveModel {
        id: Set(id),
        org_id: Set(org_id),
        type_key: Set(def.key.clone()),
        type_version: Set(s.type_version(&def.key)),
        title: Set(title),
        native_id: Set(id.to_string()),
        properties: Set(Value::Object(props)),
        source_ref: Set(Some(actor.source_ref.clone())),
        ai_generated: Set(actor.ai.generated),
        ai_model: Set(actor.ai.model.clone()),
        ai_instruction: Set(actor.ai.instructions.clone()),
        approved_by: Set(actor.ai.approved_by),
        version: Set(1),
        ..Default::default()
    }
    .insert(db)
    .await?;
    trace_transitions(db, def, actor, None, &row).await?;
    let v = view(&row, s);
    super::recurrence::refresh_row_logged(db, &row, def).await;
    changes::write(
        db,
        vec![Change::object(
            org_id,
            "object.create",
            &actor.source_ref,
            Value::Null,
            &v,
        )],
    )
    .await?;
    Ok(v)
}

/// Updates title and properties on `expected_version` (409 otherwise).
/// For a system object only the extra properties are written.
pub async fn update(
    db: &DatabaseConnection,
    org_id: i64,
    actor: &Actor,
    id: Uuid,
    input: &ObjectInput,
) -> Result<ObjectView> {
    let (view, conclusion) = update_on(db, org_id, actor, id, input).await?;
    if let Some(page) = conclusion {
        super::cases::on_concluded(db, org_id, actor, &page).await;
    }
    Ok(view)
}

/// `update` on any connection, a scenario's transaction included (D1449). It returns the
/// conclusion page of a case that just concluded: the caller versions it after its commit.
pub async fn update_on<C: ConnectionTrait + sea_orm::TransactionTrait>(
    db: &C,
    org_id: i64,
    actor: &Actor,
    id: Uuid,
    input: &ObjectInput,
) -> Result<(ObjectView, Option<String>)> {
    match update_now(db, org_id, actor, id, input).await {
        Err(OntologyError::TransitionNeedsApproval { routing }) => {
            Err(OntologyError::TransitionProposed(
                propose_transition(db, org_id, actor, id, input, *routing).await?,
            ))
        }
        r => r,
    }
}

/// A change whose transition asks for approvals becomes an `object_update` proposal on
/// the version read, with the transition's steps (proposals.md D1062). The same request
/// on the same version answers the open proposal; refused once, it waits for a new version.
async fn propose_transition<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    actor: &Actor,
    id: Uuid,
    input: &ObjectInput,
    mut routing: Routing,
) -> Result<Uuid> {
    use pnex_core::ontology::proposal::{ProposalInput, ProposalKind};
    super::proposal_routing::forget_gone(db, org_id, &mut routing).await?;
    let row = find(db, org_id, id).await?;
    let values: Map<String, Value> = input
        .properties
        .iter()
        .filter(|(k, v)| row.properties.get(k.as_str()) != Some(*v))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let p = ProposalInput {
        kind: Some(ProposalKind::ObjectUpdate),
        type_key: row.type_key.clone(),
        target_id: Some(id.to_string()),
        title: Some(input.title.clone()).filter(|t| *t != row.title),
        values,
        base_version: input.expected_version,
        evidence: Value::Null,
        // An AI client writes for a person: the inbox says so, and never takes it for one.
        origin: match (actor.performer, actor.source_ref.strip_prefix("manual:")) {
            (Some(pnex_core::ontology::schema::Performer::Agent), Some(user)) => {
                format!("assistant:{user}")
            }
            _ => actor.source_ref.clone(),
        },
        routing,
        ..Default::default()
    };
    let scope = format!("@{}", input.expected_version.unwrap_or(row.version));
    if let Some(p) =
        super::proposals::propose_with(db, org_id, &p, actor.user_id, &scope, &[], true).await?
    {
        // Whoever asked the machine is the person who decides, as long as no step is asked.
        db.execute_raw(sea_orm::Statement::from_sql_and_values(
            sea_orm::DatabaseBackend::Postgres,
            "UPDATE proposals SET author_may_accept = true WHERE id = $1 AND org_id = $2",
            [p.into(), org_id.into()],
        ))
        .await?;
        return Ok(p);
    }
    let open = db
        .query_one_raw(sea_orm::Statement::from_sql_and_values(
            sea_orm::DatabaseBackend::Postgres,
            "SELECT id FROM proposals WHERE org_id = $1 AND kind = 'object_update' \
               AND target_id = $2 AND status = 'proposed' ORDER BY created_at DESC LIMIT 1",
            [org_id.into(), id.to_string().into()],
        ))
        .await?;
    open.and_then(|r| r.try_get::<Uuid>("", "id").ok())
        .ok_or(OntologyError::ProposalDecided)
}

async fn update_now<C: ConnectionTrait + sea_orm::TransactionTrait>(
    db: &C,
    org_id: i64,
    actor: &Actor,
    id: Uuid,
    input: &ObjectInput,
) -> Result<(ObjectView, Option<String>)> {
    use sea_orm::TransactionSession;
    crate::services::ontology::changes::deferred(async {
        // One transaction: a failure after the write leaves nothing behind its error.
        let txn = db.begin().await?;
        let written = update_in(&txn, org_id, actor, id, input).await?;
        txn.commit().await?;
        crate::services::ontology::changes::flush();
        Ok(written)
    })
    .await
}

/// `update` inside a transaction; returns the conclusion page of a case
/// that just concluded (its versioning runs after the commit).
pub async fn update_in<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    actor: &Actor,
    id: Uuid,
    input: &ObjectInput,
) -> Result<(ObjectView, Option<String>)> {
    update_in_with(db, &schema(db, org_id).await?, org_id, actor, id, input).await
}

/// `update_in` on a schema already loaded (a bulk import loads it once).
pub async fn update_in_with<C: ConnectionTrait>(
    db: &C,
    s: &OrgSchema,
    org_id: i64,
    actor: &Actor,
    id: Uuid,
    input: &ObjectInput,
) -> Result<(ObjectView, Option<String>)> {
    let row = find(db, org_id, id).await?;
    if row.valid_to.is_some() {
        return Err(OntologyError::NotFound);
    }
    if row.erased_at.is_some() {
        return Err(OntologyError::Erased);
    }
    let Some(def) = s.object_type(&row.type_key) else {
        return Err(OntologyError::NotFound);
    };
    require_role(def, actor)?;
    let Some(expected) = input.expected_version else {
        return Err(super::invalid("expected_version", FIELD_REQUIRED));
    };
    let title = if def.native() {
        row.title.clone()
    } else {
        check_title(&input.title)?
    };
    let mut props = check_properties(db, org_id, def, &input.properties).await?;
    stamp(def, actor, row.properties.as_object(), &mut props);
    check_transitions(s, def, actor, row.properties.as_object(), &props)?;
    check_lifecycle(def, row.properties.as_object(), &props)?;
    super::row_policies::check_write(db, org_id, actor, &def.key, &props).await?;
    check_unique(db, org_id, def, &props, Some(id)).await?;
    // Checked when the status changes, not on every later edit.
    let status_changed = row.properties.get("status") != props.get("status");
    let concluded = status_changed
        && def.key == KIND_CASE
        && props.get(CASE_STATUS).and_then(Value::as_str) == Some(CASE_CONCLUDED);
    let conclusion = props
        .get(CASE_CONCLUSION_PAGE)
        .and_then(Value::as_str)
        .filter(|_| concluded)
        .map(String::from);
    if status_changed {
        check_claim(db, org_id, def, Some(id), &props).await?;
    }
    let now = sea_orm::prelude::DateTimeWithTimeZone::from(chrono::Utc::now());
    let done = objects::Entity::update_many()
        .col_expr(objects::Column::Title, Expr::value(title))
        .col_expr(
            objects::Column::Properties,
            Expr::value(Value::Object(props)),
        )
        .col_expr(
            objects::Column::TypeVersion,
            Expr::value(s.type_version(&def.key)),
        )
        .col_expr(
            objects::Column::SourceRef,
            Expr::value(actor.source_ref.clone()),
        )
        .col_expr(
            objects::Column::AiGenerated,
            Expr::value(actor.ai.generated),
        )
        .col_expr(
            objects::Column::AiModel,
            Expr::value(actor.ai.model.clone()),
        )
        .col_expr(
            objects::Column::AiInstruction,
            Expr::value(actor.ai.instructions.clone()),
        )
        .col_expr(
            objects::Column::ApprovedBy,
            Expr::value(actor.ai.approved_by),
        )
        .col_expr(objects::Column::Version, Expr::value(expected + 1))
        .col_expr(objects::Column::UpdatedAt, Expr::value(now))
        .filter(objects::Column::Id.eq(id))
        .filter(objects::Column::Version.eq(expected))
        .exec(db)
        .await?;
    if done.rows_affected != 1 {
        return Err(OntologyError::VersionConflict {
            current: row.version,
        });
    }
    let before = view(&row, s);
    let updated = find(db, org_id, id).await?;
    trace_transitions(db, def, actor, Some(&row), &updated).await?;
    let after = view(&updated, s);
    super::recurrence::refresh_row_logged(db, &updated, def).await;
    changes::write(
        db,
        vec![Change::object(
            org_id,
            "object.update",
            &actor.source_ref,
            serde_json::to_value(&before).unwrap_or_default(),
            &after,
        )],
    )
    .await?;
    Ok((after, conclusion))
}

/// Archives an org-type object: its validity closes, its open links close
/// with it (D179), nothing is deleted. System objects are deleted by their
/// own pages, which closes their identity.
pub async fn archive<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    actor: &Actor,
    id: Uuid,
) -> Result<()> {
    let s = schema(db, org_id).await?;
    let row = find(db, org_id, id).await?;
    if row.valid_to.is_some() {
        return Err(OntologyError::NotFound);
    }
    let Some(def) = s.object_type(&row.type_key) else {
        return Err(OntologyError::NotFound);
    };
    if def.native() {
        return Err(OntologyError::SystemReadOnly);
    }
    require_role(def, actor)?;
    let now = sea_orm::prelude::DateTimeWithTimeZone::from(chrono::Utc::now());
    objects::Entity::update_many()
        .col_expr(objects::Column::ValidTo, Expr::value(now))
        .col_expr(objects::Column::UpdatedAt, Expr::value(now))
        .col_expr(
            objects::Column::SourceRef,
            Expr::value(actor.source_ref.clone()),
        )
        .filter(objects::Column::Id.eq(id))
        .exec(db)
        .await?;
    // Labels and containment go like for any deleted resource (D42 purge,
    // links closed rather than deleted).
    crate::services::resources::purge_for(db, org_id, &row.type_key, &row.native_id).await?;
    super::recurrence::refresh_logged(db, org_id, id).await;
    let before = view(&row, &s);
    changes::write(
        db,
        vec![Change {
            org_id,
            action: "object.archive".into(),
            object_id: row.id.to_string(),
            type_key: row.type_key.clone(),
            source_ref: actor.source_ref.clone(),
            before: changes::Doc::of(&before),
            after: Value::Null.into(),
        }],
    )
    .await?;
    Ok(())
}

// ─────────────────────────── bulk (pipelines.md D347) ───────────────────────────

/// Rows per bulk statement (one JSON parameter each).
pub(super) const BULK_CHUNK: usize = 5_000;

fn bulk_stmt(sql: &str, values: Vec<sea_orm::Value>) -> sea_orm::Statement {
    sea_orm::Statement::from_sql_and_values(sea_orm::DatabaseBackend::Postgres, sql, values)
}

/// `check_properties` for many documents: every `ref` checked with one
/// query per target type and batch.
async fn check_refs_many<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    items: &[(&ObjectTypeDef, &Map<String, Value>)],
) -> Result<()> {
    let mut wanted: std::collections::BTreeMap<&str, Vec<(Uuid, &str)>> = Default::default();
    for (def, props) in items {
        for p in &def.properties {
            let PropertyKind::Ref { to_type } = &p.kind else {
                continue;
            };
            let Some(raw) = props.get(&p.key).and_then(Value::as_str) else {
                continue;
            };
            let id =
                Uuid::parse_str(raw).map_err(|_| super::invalid(p.key.clone(), FIELD_INVALID))?;
            wanted
                .entry(to_type)
                .or_default()
                .push((id, p.key.as_str()));
        }
    }
    for (to_type, refs) in wanted {
        for chunk in refs.chunks(BULK_CHUNK) {
            let ids: Vec<Uuid> = chunk.iter().map(|(id, _)| *id).collect();
            let found: std::collections::HashSet<Uuid> = db
                .query_all_raw(bulk_stmt(
                    "SELECT id FROM objects WHERE org_id = $1 AND type_key = $2 \
                       AND valid_to IS NULL AND id = ANY($3)",
                    vec![org_id.into(), to_type.into(), ids.into()],
                ))
                .await?
                .iter()
                .filter_map(|r| r.try_get::<Uuid>("", "id").ok())
                .collect();
            if let Some((_, key)) = chunk.iter().find(|(id, _)| !found.contains(id)) {
                return Err(super::invalid(key.to_string(), FIELD_INVALID));
            }
        }
    }
    Ok(())
}

/// `check_unique` for many documents (`except` = the object updated):
/// twice in the batch or held by another live object = `duplicate`.
async fn check_unique_many<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    items: &[(&ObjectTypeDef, &Map<String, Value>, Option<Uuid>)],
) -> Result<()> {
    // Per (type, property): the SQL of a key of several properties, and
    // natural key text → the object updated.
    type Group = (Option<String>, HashMap<String, Option<Uuid>>);
    let mut groups: std::collections::BTreeMap<(&str, &str), Group> = Default::default();
    for (def, props, except) in items {
        for p in def.properties.iter().filter(|p| p.unique) {
            let Some(k) = pnex_core::ontology::schema::natural_key(p, props) else {
                continue;
            };
            let g = groups
                .entry((def.key.as_str(), p.key.as_str()))
                .or_insert_with(|| {
                    (
                        pnex_core::ontology::schema::natural_key_sql(p),
                        HashMap::new(),
                    )
                });
            if g.1.insert(k, *except).is_some() {
                return Err(super::invalid(p.key.clone(), "duplicate"));
            }
        }
    }
    for ((type_key, key), (expr, values)) in groups {
        let sql = match &expr {
            None => "SELECT id, properties ->> $3 AS k FROM objects WHERE org_id = $1 \
                       AND type_key = $2 AND valid_to IS NULL AND properties ->> $3 = ANY($4)"
                .to_string(),
            Some(e) => format!(
                "SELECT id, {e} AS k FROM objects WHERE org_id = $1 \
                   AND type_key = $2 AND valid_to IS NULL AND $3 = $3 AND {e} = ANY($4)"
            ),
        };
        let texts: Vec<String> = values.keys().cloned().collect();
        for chunk in texts.chunks(1_000) {
            let rows = db
                .query_all_raw(bulk_stmt(
                    &sql,
                    vec![
                        org_id.into(),
                        type_key.into(),
                        key.into(),
                        chunk.to_vec().into(),
                    ],
                ))
                .await?;
            for r in rows {
                let (Ok(id), Ok(k)) = (r.try_get::<Uuid>("", "id"), r.try_get::<String>("", "k"))
                else {
                    continue;
                };
                if values.get(&k).is_some_and(|except| *except != Some(id)) {
                    return Err(super::invalid(key.to_string(), "duplicate"));
                }
            }
        }
    }
    Ok(())
}

/// Recurrence occurrences only exist for types with a recurrence property.
// shortcut: an updated object of a type that lost its recurrence property
// keeps its old occurrences until the daily sweep; per-row refresh if it matters.
async fn refresh_recurrences<C: ConnectionTrait>(db: &C, s: &OrgSchema, rows: &[objects::Model]) {
    for row in rows {
        if let Some(def) = s.object_type(&row.type_key) {
            if !super::recurrence::recurrence_keys(def).is_empty() {
                super::recurrence::refresh_row_logged(db, row, def).await;
            }
        }
    }
}

/// `create_with` for many objects (imports): the same checks, a few
/// queries per type and batch instead of several per object. Claims keep
/// the one-by-one path (their rule reads links). Ids in input order.
pub async fn create_many_with<C: ConnectionTrait>(
    db: &C,
    s: &OrgSchema,
    org_id: i64,
    actor: &Actor,
    inputs: &[ObjectInput],
) -> Result<Vec<Uuid>> {
    let mut ids = vec![Uuid::nil(); inputs.len()];
    let mut checked: Vec<(usize, &ObjectTypeDef, String, Map<String, Value>)> = Vec::new();
    for (i, input) in inputs.iter().enumerate() {
        let Some(def) = s.object_type(&input.type_key) else {
            return Err(super::invalid("type_key", FIELD_INVALID));
        };
        if def.native() {
            return Err(OntologyError::SystemReadOnly);
        }
        require_role(def, actor)?;
        if is_claim(def) {
            let v = create_with(db, s, org_id, actor, input).await?;
            ids[i] = Uuid::parse_str(&v.id).map_err(|_| OntologyError::NotFound)?;
            continue;
        }
        let title = check_title(&input.title)?;
        let mut props = check_values(&def.properties, &input.properties)?;
        stamp(def, actor, None, &mut props);
        check_transitions(s, def, actor, None, &props)?;
        check_lifecycle(def, None, &props)?;
        checked.push((i, def, title, props));
    }
    let docs: Vec<_> = checked.iter().map(|(_, d, _, p)| (*d, p)).collect();
    check_refs_many(db, org_id, &docs).await?;
    let docs: Vec<_> = checked.iter().map(|(_, d, _, p)| (*d, p, None)).collect();
    check_unique_many(db, org_id, &docs).await?;
    for chunk in checked.chunks(BULK_CHUNK) {
        let mut recs = Vec::with_capacity(chunk.len());
        for (i, def, title, props) in chunk {
            ids[*i] = Uuid::new_v4();
            recs.push(serde_json::json!({
                "id": ids[*i],
                "type_key": def.key,
                "type_version": s.type_version(&def.key),
                "title": title,
                "properties": props,
            }));
        }
        let rows = objects::Entity::find()
            .from_raw_sql(bulk_stmt(
                "INSERT INTO objects (id, org_id, type_key, type_version, title, native_id, \
                   properties, source_ref, version, ai_generated, ai_model, approved_by, ai_instruction) \
                 SELECT u.id, $1, u.type_key, u.type_version, u.title, u.id::text, u.properties, $2, 1, \
                   $4, $5, $6, $7 \
                 FROM jsonb_to_recordset($3::jsonb) AS u(id uuid, type_key text, type_version int, \
                   title text, properties jsonb) \
                 RETURNING *",
                vec![
                    org_id.into(),
                    actor.source_ref.clone().into(),
                    Value::Array(recs).into(),
                    actor.ai.generated.into(),
                    actor.ai.model.clone().into(),
                    actor.ai.approved_by.into(),
                    actor.ai.instructions.clone().into(),
                ],
            ))
            .all(db)
            .await?;
        refresh_recurrences(db, s, &rows).await;
        let mut written = Vec::with_capacity(rows.len());
        for row in &rows {
            if let Some(def) = s.object_type(&row.type_key) {
                trace_transitions(db, def, actor, None, row).await?;
            }
            written.push(Change::object(
                org_id,
                "object.create",
                &actor.source_ref,
                Value::Null,
                &view(row, s),
            ));
        }
        changes::write(db, written).await?;
    }
    Ok(ids)
}

/// `update_in_with` for many objects on their `expected_version`
/// (imports): one statement per batch. Claims and cases keep the
/// one-by-one path (status rules, conclusion).
pub async fn update_many_with<C: ConnectionTrait>(
    db: &C,
    s: &OrgSchema,
    org_id: i64,
    actor: &Actor,
    inputs: &[(Uuid, ObjectInput)],
) -> Result<()> {
    let mut rows: HashMap<Uuid, objects::Model> = HashMap::with_capacity(inputs.len());
    for chunk in inputs.chunks(BULK_CHUNK) {
        rows.extend(super::links::refs(db, org_id, chunk.iter().map(|(id, _)| *id)).await?);
    }
    let mut checked: Vec<(
        &objects::Model,
        &ObjectTypeDef,
        i32,
        String,
        Map<String, Value>,
    )> = Vec::new();
    for (id, input) in inputs {
        let row = rows.get(id).ok_or(OntologyError::NotFound)?;
        if row.valid_to.is_some() {
            return Err(OntologyError::NotFound);
        }
        if row.erased_at.is_some() {
            return Err(OntologyError::Erased);
        }
        let Some(def) = s.object_type(&row.type_key) else {
            return Err(OntologyError::NotFound);
        };
        require_role(def, actor)?;
        let Some(expected) = input.expected_version else {
            return Err(super::invalid("expected_version", FIELD_REQUIRED));
        };
        if is_claim(def) || def.key == KIND_CASE {
            update_in_with(db, s, org_id, actor, *id, input).await?;
            continue;
        }
        if row.version != expected {
            return Err(OntologyError::VersionConflict {
                current: row.version,
            });
        }
        let title = if def.native() {
            row.title.clone()
        } else {
            check_title(&input.title)?
        };
        let mut props = check_values(&def.properties, &input.properties)?;
        stamp(def, actor, row.properties.as_object(), &mut props);
        check_transitions(s, def, actor, row.properties.as_object(), &props)?;
        check_lifecycle(def, row.properties.as_object(), &props)?;
        checked.push((row, def, expected, title, props));
    }
    let docs: Vec<_> = checked.iter().map(|(_, d, _, _, p)| (*d, p)).collect();
    check_refs_many(db, org_id, &docs).await?;
    let docs: Vec<_> = checked
        .iter()
        .map(|(r, d, _, _, p)| (*d, p, Some(r.id)))
        .collect();
    check_unique_many(db, org_id, &docs).await?;
    for chunk in checked.chunks(BULK_CHUNK) {
        let recs: Vec<Value> = chunk
            .iter()
            .map(|(row, def, expected, title, props)| {
                serde_json::json!({
                    "id": row.id,
                    "version": expected,
                    "title": title,
                    "properties": props,
                    "type_version": s.type_version(&def.key),
                })
            })
            .collect();
        let updated = objects::Entity::find()
            .from_raw_sql(bulk_stmt(
                "UPDATE objects o SET title = u.title, properties = u.properties, \
                   type_version = u.type_version, source_ref = $2, version = u.version + 1, \
                   updated_at = now(), ai_generated = $4, ai_model = $5, approved_by = $6, ai_instruction = $7 \
                 FROM jsonb_to_recordset($3::jsonb) AS u(id uuid, version int, title text, \
                   properties jsonb, type_version int) \
                 WHERE o.org_id = $1 AND o.id = u.id AND o.version = u.version \
                 RETURNING o.*",
                vec![
                    org_id.into(),
                    actor.source_ref.clone().into(),
                    Value::Array(recs).into(),
                    actor.ai.generated.into(),
                    actor.ai.model.clone().into(),
                    actor.ai.approved_by.into(),
                    actor.ai.instructions.clone().into(),
                ],
            ))
            .all(db)
            .await?;
        if updated.len() != chunk.len() {
            let done: std::collections::HashSet<Uuid> = updated.iter().map(|o| o.id).collect();
            let row = chunk
                .iter()
                .find(|(r, ..)| !done.contains(&r.id))
                .map(|c| c.0);
            return Err(OntologyError::VersionConflict {
                current: row.map_or(0, |r| r.version),
            });
        }
        refresh_recurrences(db, s, &updated).await;
        let mut written = Vec::with_capacity(updated.len());
        for after in &updated {
            if let Some(def) = s.object_type(&after.type_key) {
                trace_transitions(db, def, actor, rows.get(&after.id), after).await?;
            }
            let before = rows.get(&after.id).map(|b| view(b, s));
            written.push(Change::object(
                org_id,
                "object.update",
                &actor.source_ref,
                serde_json::to_value(&before).unwrap_or_default(),
                &view(after, s),
            ));
        }
        changes::write(db, written).await?;
    }
    Ok(())
}

/// Colour of an object: its first coloured enum property that holds a
/// value (crm.md D339).
pub fn color_of(s: &OrgSchema, o: &objects::Model) -> Option<String> {
    s.object_type(&o.type_key)?
        .properties
        .iter()
        .filter(|p| !p.colors.is_empty())
        .find_map(|p| p.color_of(o.properties.get(&p.key)?))
        .map(str::to_string)
}

/// Colour of each system object of `type_key` (by native id). Nothing is
/// read when the type has no coloured property.
pub async fn colors_of<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    type_key: &str,
    native_ids: &[String],
) -> Result<HashMap<String, String>> {
    if native_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let s = schema(db, org_id).await?;
    let colored = s
        .object_type(type_key)
        .is_some_and(|d| d.properties.iter().any(|p| !p.colors.is_empty()));
    if !colored {
        return Ok(HashMap::new());
    }
    let rows = objects::Entity::find()
        .filter(objects::Column::OrgId.eq(org_id))
        .filter(objects::Column::TypeKey.eq(type_key))
        .filter(objects::Column::NativeId.is_in(native_ids.to_vec()))
        .filter(objects::Column::ValidTo.is_null())
        .all(db)
        .await?;
    Ok(rows
        .iter()
        .filter_map(|o| Some((o.native_id.clone(), color_of(&s, o)?)))
        .collect())
}
