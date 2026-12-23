//! The plan of a change of an object type (ontology-evolution.md D1510): what it does to the stored
//! values and to what names the type, computed without a write; the lock of a type.
//!
//! Every dependent counts in the effect and in the fingerprint; one the reader may not see
//! is counted and never named.

use std::collections::{BTreeMap, HashMap, HashSet};

use pnex_core::ontology::api::ObjectTypeInput;
use pnex_core::ontology::conversion::Conversion;
use pnex_core::ontology::proposal::{
    ProposalDecision, ProposalInput, ProposalKind, ProposalStatus, ProposalView, Routing,
};
use pnex_core::ontology::schema::Performer;
use pnex_core::ontology::type_plan::{
    fingerprint_text, Dependent, DependentKind, Effect, HiddenDependents, LockedType, Touch,
    TypeDiff, TypeLock, TypeLockInput, TypePlan, LOCK_REASON_MAX,
};
use pnex_core::ontology::ObjectTypeDef;
use pnex_core::provenance::Provenance;
use sea_orm::{
    ConnectionTrait, DatabaseBackend, DatabaseConnection, DbErr, QueryResult, Statement,
};
use serde_json::{json, Value};
use sha2::Digest;
use uuid::Uuid;

use super::{convert, invalid, object_sets, proposals, Actor, OntologyError, Result};
use crate::services::iam::Grants;

/// Who reads a plan.
pub struct Reader<'a> {
    pub user_id: i64,
    pub grants: &'a Grants,
    /// Manages the object sets of the org.
    pub admin: bool,
}

fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(DatabaseBackend::Postgres, sql, values)
}

/// Something that may name a type, cut in the parts scanned alone.
struct Document {
    kind: DependentKind,
    id: String,
    name: String,
    /// Its object, which may carry a marking.
    object: Option<String>,
    parts: Vec<Value>,
    /// The key other documents name it by (object sets).
    key: Option<String>,
}

/// Every document of the org that may name a type.
pub struct Documents(Vec<Document>);

fn list(v: Option<&Value>) -> Vec<Value> {
    v.and_then(Value::as_array).cloned().unwrap_or_default()
}

/// An application: its sets, its screens and the rest. A screen names a set by its key in
/// the application, so the set is put beside it.
fn app_parts(r: &QueryResult) -> std::result::Result<Vec<Value>, DbErr> {
    let sets: Value = r.try_get("", "object_sets")?;
    let mut parts: Vec<Value> = Vec::new();
    for screen in list(Some(&r.try_get::<Value>("", "screens")?)) {
        let text = screen.to_string();
        let used: Vec<&Value> = sets
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(k, _)| text.contains(&format!("\"{k}\"")))
            .map(|(_, v)| v)
            .collect();
        parts.push(json!({ "screen": screen, "sets": used }));
    }
    parts.extend(
        sets.as_object()
            .into_iter()
            .flatten()
            .map(|(_, v)| v.clone()),
    );
    for c in ["scope", "variables", "actions"] {
        parts.push(r.try_get("", c)?);
    }
    Ok(parts)
}

/// A pipeline: each mapping of a write alone, then each step whole.
fn pipeline_parts(document: &str) -> Vec<Value> {
    // One that no longer parses cannot run: it depends on nothing.
    let doc: Value = serde_saphyr::from_str(document).unwrap_or_default();
    let mut parts = Vec::new();
    for mut step in list(doc.get("steps")) {
        if let Some(objects) = step.pointer_mut("/write/objects/objects") {
            parts.extend(list(Some(&objects.take())));
        }
        parts.push(step);
    }
    parts
}

impl Documents {
    // shortcut: every document of the org is read at each plan; fine up to thousands, index
    // the types each one names when an org holds more.
    pub async fn load(db: &DatabaseConnection, org_id: i64) -> Result<Self> {
        let mut out = Vec::new();
        let rows = async |sql: &str| db.query_all_raw(stmt(sql, vec![org_id.into()])).await;
        let mut add = |kind, r: &QueryResult, parts| -> std::result::Result<(), DbErr> {
            out.push(Document {
                kind,
                id: r.try_get("", "id")?,
                name: r.try_get("", "name")?,
                object: r.try_get("", "object")?,
                parts,
                key: r.try_get("", "key")?,
            });
            Ok(())
        };
        for r in rows(
            "SELECT id::text, name, NULL::text AS object, key, query FROM object_sets \
             WHERE org_id = $1",
        )
        .await?
        {
            add(DependentKind::ObjectSet, &r, vec![r.try_get("", "query")?])?;
        }
        for r in rows(
            "SELECT f.id::text, f.name, f.object_id::text AS object, NULL::text AS key, v.graph \
             FROM flows f JOIN flow_versions v ON v.id = f.deployed_version_id \
             WHERE f.org_id = $1",
        )
        .await?
        {
            let graph: Value = r.try_get("", "graph")?;
            let nodes = list(graph.get("nodes"));
            let configs = nodes.iter().filter_map(|n| n.get("config").cloned());
            add(DependentKind::Flow, &r, configs.collect())?;
        }
        for r in rows(
            "SELECT id::text, name, NULL::text AS object, NULL::text AS key, condition, propose \
             FROM rules WHERE org_id = $1",
        )
        .await?
        {
            let propose: Option<Value> = r.try_get("", "propose")?;
            // What a rule proposes is about the objects its condition reads.
            let part = json!({ "condition": r.try_get::<Value>("", "condition")?,
                "propose": propose });
            add(DependentKind::Rule, &r, vec![part])?;
        }
        for r in rows(
            "SELECT d.id::text, d.name, d.object_id::text AS object, NULL::text AS key, v.layout \
             FROM dashboards d JOIN dashboard_versions v ON v.dashboard_id = d.id \
               AND v.version_number = d.current_version_number WHERE d.org_id = $1",
        )
        .await?
        {
            let mut layout: Value = r.try_get("", "layout")?;
            let widgets = layout.get_mut("widgets").map(Value::take);
            let of = layout.get("object_type").cloned().unwrap_or_default();
            let mut parts = vec![layout];
            // The widgets of a type dashboard read the properties of its type.
            let each = list(widgets.as_ref()).into_iter();
            parts.extend(each.map(|w| json!({ "object_type": of, "widget": w })));
            add(DependentKind::Dashboard, &r, parts)?;
        }
        for r in rows(
            "SELECT id::text, name, NULL::text AS object, NULL::text AS key, scope, object_sets, \
               screens, variables, actions FROM apps WHERE org_id = $1",
        )
        .await?
        {
            let parts = app_parts(&r)?;
            add(DependentKind::App, &r, parts)?;
        }
        for r in rows(
            "SELECT a.id::text, a.name, NULL::text AS object, NULL::text AS key, a.spec, \
               ARRAY(SELECT v.body FROM ai_instructions i JOIN ai_instruction_versions v \
                 ON v.instruction_id = i.id WHERE i.org_id = a.org_id \
                 AND strpos(a.spec::text, i.id::text) > 0) AS bodies \
             FROM agents a WHERE a.org_id = $1",
        )
        .await?
        {
            let bodies: Vec<String> = r.try_get("", "bodies")?;
            let parts = vec![r.try_get("", "spec")?, json!(bodies)];
            add(DependentKind::Agent, &r, parts)?;
        }
        for r in rows(
            "SELECT id::text, name, NULL::text AS object, NULL::text AS key, document \
             FROM pipelines WHERE org_id = $1",
        )
        .await?
        {
            let document: String = r.try_get("", "document")?;
            add(DependentKind::Import, &r, pipeline_parts(&document))?;
        }
        // The values the members hold count: once out of the list, they show no object.
        for r in rows(
            "SELECT t.key AS id, p.attribute AS name, NULL::text AS object, NULL::text AS key, \
               p.property, coalesce((SELECT jsonb_agg(m.attributes -> p.attribute) \
                 FROM organization_members m WHERE m.org_id = p.org_id \
                   AND m.attributes ? p.attribute), '[]') AS held \
             FROM row_policies p JOIN object_types t ON t.id = p.object_type_id \
             WHERE p.org_id = $1",
        )
        .await?
        {
            let part = json!({ "object_type": r.try_get::<String>("", "id")?,
                "property": r.try_get::<String>("", "property")?,
                "held": r.try_get::<Value>("", "held")? });
            add(DependentKind::RowPolicy, &r, vec![part])?;
        }
        for sp in crate::services::pipeline_engine::store::installed_all(db, org_id).await? {
            out.push(Document {
                kind: DependentKind::Import,
                id: sp.id(),
                name: sp.doc.name.clone(),
                object: None,
                parts: pipeline_parts(sp.text),
                key: None,
            });
        }
        out.extend(pages(db, org_id).await?);
        Ok(Self(out))
    }

    /// What names the type of `diff`, hidden ones included, the worst effect first.
    fn of(&self, diff: &TypeDiff) -> Vec<(Dependent, Option<&str>)> {
        let mut sets: BTreeMap<String, Touch> = BTreeMap::new();
        let mut found = Vec::new();
        // Object sets come first: the others name them.
        for d in &self.0 {
            let Some(t) = diff.touch(d.kind, &d.parts, &sets) else {
                continue;
            };
            if let Some(key) = &d.key {
                sets.insert(key.clone(), t.clone());
            }
            let dependent = Dependent {
                kind: d.kind,
                id: d.id.clone(),
                name: d.name.clone(),
                effect: t.effect,
                properties: t.properties.into_iter().collect(),
            };
            found.push((dependent, d.object.as_deref()));
        }
        found.sort_by(|(a, _), (b, _)| {
            (b.effect, a.kind, &a.name, &a.id).cmp(&(a.effect, b.kind, &b.name, &b.id))
        });
        found
    }

    /// Does the change break something that names the type?
    pub fn breaks(&self, old: &ObjectTypeDef, new: &ObjectTypeDef) -> bool {
        let diff = TypeDiff::new(old, new);
        self.of(&diff)
            .iter()
            .any(|(d, _)| d.effect == Effect::Broken)
    }
}

/// The live blocks of the pages; the text of a page is not read.
async fn pages(db: &DatabaseConnection, org_id: i64) -> Result<Vec<Document>> {
    use crate::services::pages::{self, pdf::Part};
    // An update is not compressed: a page without a live block is not opened.
    let rows = db
        .query_all_raw(stmt(
            "SELECT d.id, d.title, d.object_id::text AS object FROM docs d WHERE d.org_id = $1 \
               AND (position(convert_to($2, 'UTF8') in coalesce(d.snapshot, ''::bytea)) > 0 \
                 OR EXISTS (SELECT 1 FROM doc_updates u WHERE u.doc_id = d.id \
                   AND position(convert_to($2, 'UTF8') in u.data) > 0))",
            vec![org_id.into(), pnex_core::pages::LIVE_BLOCK.into()],
        ))
        .await?;
    let mut out = Vec::new();
    for r in rows {
        let id: Uuid = r.try_get("", "id")?;
        let doc = match pages::load(db, id).await {
            Ok(d) => d,
            Err(e) => return Err(OntologyError::Db(DbErr::Custom(e.to_string()))),
        };
        let live = pages::pdf::parts_of(&doc)
            .into_iter()
            .filter_map(|p| match p {
                Part::Live(l) if l.source == "sql" => Some(json!({ "sql": l.sql })),
                Part::Live(l) => serde_json::from_str(&l.query).ok(),
                _ => None,
            });
        out.push(Document {
            kind: DependentKind::Page,
            id: id.to_string(),
            name: r.try_get("", "title")?,
            object: r.try_get("", "object")?,
            parts: live.collect(),
            key: None,
        });
    }
    Ok(out)
}

/// The permission that shows a dependent.
fn permission(kind: DependentKind) -> &'static str {
    match kind {
        DependentKind::Flow => "flows:read",
        DependentKind::Rule => "rules:read",
        DependentKind::Dashboard => "dashboards:read",
        DependentKind::Page => "docs:read",
        DependentKind::App => "apps:read",
        DependentKind::Agent => "agents:read",
        DependentKind::Import => "pipelines:read",
        DependentKind::ObjectSet => "ontology:read",
        DependentKind::RowPolicy => "iam:read",
    }
}

/// The locks of the org, by type key.
pub async fn locks<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
) -> std::result::Result<HashMap<String, TypeLock>, DbErr> {
    let rows = db
        .query_all_raw(stmt(
            "SELECT t.key, t.lock_reason, t.locked_at, \
               coalesce(nullif(trim(u.full_name), ''), u.email) AS by \
             FROM object_types t LEFT JOIN users u ON u.id = t.locked_by \
             WHERE t.org_id = $1 AND t.lock_reason IS NOT NULL",
            vec![org_id.into()],
        ))
        .await?;
    rows.iter()
        .map(|r| {
            let at: sea_orm::prelude::DateTimeWithTimeZone = r.try_get("", "locked_at")?;
            let lock = TypeLock {
                reason: r.try_get("", "lock_reason")?,
                by: r.try_get("", "by")?,
                at: at.to_rfc3339(),
            };
            Ok((r.try_get("", "key")?, lock))
        })
        .collect()
}

/// Sets or removes the lock of a type, with a reason, in the journal of the org.
pub async fn set_lock(
    db: &DatabaseConnection,
    org_id: i64,
    user_id: i64,
    key: &str,
    input: &TypeLockInput,
) -> Result<()> {
    let reason = input.reason.trim();
    if reason.is_empty() {
        return Err(invalid("reason", pnex_core::err_codes::FIELD_REQUIRED));
    }
    if reason.chars().count() > LOCK_REASON_MAX {
        let max = pnex_core::err_codes::FIELD_MAX_LENGTH;
        return Err(invalid("reason", format!("{max}:{LOCK_REASON_MAX}")));
    }
    let done = db
        .execute_raw(stmt(
            "UPDATE object_types SET lock_reason = CASE WHEN $3 THEN $4 END, \
               locked_by = CASE WHEN $3 THEN $5::bigint END, \
               locked_at = CASE WHEN $3 THEN now() END WHERE org_id = $1 AND key = $2",
            vec![
                org_id.into(),
                key.into(),
                input.locked.into(),
                reason.into(),
                user_id.into(),
            ],
        ))
        .await?;
    if done.rows_affected() == 0 {
        // A system type without a property of the org has no row to lock.
        return Err(match pnex_core::ontology::is_system_key(key) {
            true => OntologyError::SystemReadOnly,
            false => OntologyError::NotFound,
        });
    }
    let action = match input.locked {
        true => "type_locked",
        false => "type_unlocked",
    };
    let detail = json!({ "type_key": key, "reason": reason });
    crate::services::governance::journal(org_id, user_id, action, detail);
    Ok(())
}

/// The definition the org would hold once `input` is written.
fn target(held: &ObjectTypeDef, input: &ObjectTypeDef) -> ObjectTypeDef {
    if !held.system {
        return input.clone();
    }
    // A system type only takes properties; its built-in ones stay (D176).
    ObjectTypeDef {
        properties: super::types::with_built_in(&held.key, &input.properties),
        ..held.clone()
    }
}

/// Computes the plan of `input` on the current version; writes nothing.
pub async fn plan(
    db: &DatabaseConnection,
    org_id: i64,
    who: &Reader<'_>,
    key: &str,
    input: &ObjectTypeInput,
) -> Result<TypePlan> {
    if input.def.key != key {
        return Err(invalid("key", pnex_core::err_codes::FIELD_INVALID));
    }
    let s = super::schema(db, org_id).await?;
    let held = s.object_type(key).ok_or(OntologyError::NotFound)?;
    let base_version = s.type_version(key).unwrap_or_default();
    if input.expected_version.is_some_and(|v| v != base_version) {
        let current = base_version;
        return Err(OntologyError::VersionConflict { current });
    }
    super::types::check_input(&s, held.system, &input.def)?;
    let new = target(held, &input.def);
    let count =
        async |conv: &[Conversion]| convert::objects_of(db, org_id, held, &new, conv, None).await;
    let needed = count(&[]).await?;
    let unresolved = match input.conversions.is_empty() {
        true => needed.clone(),
        false => count(&input.conversions).await?,
    };
    let diff = TypeDiff::new(held, &new);
    let found = Documents::load(db, org_id).await?;
    let found = found.of(&diff);
    let lock = locks(db, org_id).await?.remove(key);

    let broken = |d: &Dependent| d.effect == Effect::Broken;
    let needs_person =
        !needed.is_empty() || !input.conversions.is_empty() || found.iter().any(|(d, _)| broken(d));
    let worst = found
        .iter()
        .map(|(d, _)| d.effect)
        .max()
        .unwrap_or(Effect::None);
    let effect = match (needed.is_empty(), input.conversions.is_empty()) {
        (false, _) => Effect::Broken,
        (true, false) => worst.max(Effect::Changed),
        (true, true) => worst,
    };
    let every: Vec<Dependent> = found.iter().map(|(d, _)| d.clone()).collect();
    let text = fingerprint_text(
        base_version,
        &input.def,
        &input.conversions,
        &needed,
        &every,
        lock.as_ref(),
    );
    let mut marked = crate::services::governance::hidden_objects(db, org_id, who.user_id).await?;
    let rules = super::row_policies::rules_of(db, org_id, who.user_id).await?;
    let ids = found
        .iter()
        .filter_map(|(_, o)| o.and_then(|o| o.parse().ok()));
    marked.extend(super::row_policies::out_of_rows(db, org_id, &rules, ids.collect()).await?);
    let sets = visible_sets(db, org_id, who).await?;
    let mut hidden = HiddenDependents::default();
    let mut dependents = Vec::new();
    for (d, object) in found {
        let seen = who.grants.can(permission(d.kind))
            && object.is_none_or(|o| !marked.contains(o))
            && (d.kind != DependentKind::ObjectSet || sets.contains(&d.id));
        match (seen, d.effect) {
            (true, _) => dependents.push(d),
            (false, Effect::Broken) => hidden.broken += 1,
            (false, Effect::Changed) => hidden.changed += 1,
            (false, Effect::None) => hidden.none += 1,
        }
    }
    Ok(TypePlan {
        type_key: key.to_string(),
        base_version,
        fingerprint: hex::encode(sha2::Sha256::digest(text)),
        effect,
        needs_person,
        objects: super::types::live(db, org_id, key).await?,
        added: diff.added,
        removed: diff.removed,
        changed: diff.changed,
        rules: diff.rules,
        conversions_needed: needed,
        unresolved,
        dependents,
        hidden,
        lock,
    })
}

async fn visible_sets(
    db: &DatabaseConnection,
    org_id: i64,
    who: &Reader<'_>,
) -> Result<HashSet<String>> {
    let reader = object_sets::Reader {
        org_id,
        user_id: who.user_id,
        admin: who.admin,
        person: true,
    };
    object_sets::visible_ids(db, &reader).await
}

/// A locked type keeps what depends on it and its stored values: a conversion rewrites
/// them, even when the definition stays.
/// The lifecycle refuses the change (D1447): a step back to a draft, or an active property
/// removed. Read by the plan as by the apply, so a clean plan is never refused later.
pub(super) async fn check_life<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    key: &str,
    input: &ObjectTypeInput,
) -> Result<()> {
    use pnex_core::ontology::lifecycle::{check_change, Refusal};
    let s = super::schema(db, org_id).await?;
    let Some(old) = s.object_type(key) else {
        return Ok(());
    };
    check_change(old, &input.def, chrono::Utc::now().date_naive()).map_err(|r| match r {
        Refusal::Backwards(field) => {
            invalid(&format!("def.{field}"), pnex_core::err_codes::FIELD_INVALID)
        }
        Refusal::StillActive(key) => OntologyError::StillActive {
            kind: "property",
            key,
        },
    })
}

/// The plan of a change the lifecycle allows: what the plan route and the assistant read.
pub async fn plan_checked(
    db: &DatabaseConnection,
    org_id: i64,
    who: &Reader<'_>,
    key: &str,
    input: &ObjectTypeInput,
) -> Result<TypePlan> {
    let p = plan(db, org_id, who, key, input).await?;
    check_life(db, org_id, key, input).await?;
    Ok(p)
}

pub(super) fn check_lock(plan: &TypePlan, input: &ObjectTypeInput) -> Result<()> {
    let touches = plan.effect == Effect::Broken || !input.conversions.is_empty();
    match plan.lock.as_ref().filter(|_| touches) {
        None => Ok(()),
        Some(l) => Err(OntologyError::TypeLocked {
            types: vec![LockedType {
                type_key: plan.type_key.clone(),
                reason: l.reason.clone(),
            }],
        }),
    }
}

/// How long a change waits for a person.
const PROPOSAL_TTL_S: i64 = 7 * 24 * 3600;

/// Files the change for a person to decide (D563): the definition, its conversions and the
/// fingerprint of the plan. The same change on the same plan answers the proposal it filed.
pub async fn propose(
    db: &DatabaseConnection,
    org_id: i64,
    who: &Reader<'_>,
    actor: &Actor,
    key: &str,
    input: &ObjectTypeInput,
) -> Result<ProposalView> {
    let plan = plan(db, org_id, who, key, input).await?;
    check_lock(&plan, input)?;
    check_life(db, org_id, key, input).await?;
    if input.plan.as_ref().is_some_and(|p| *p != plan.fingerprint) {
        return Err(OntologyError::TypePlanStale);
    }
    let by = match actor.performer {
        Some(Performer::Human) => "manual",
        Some(Performer::Agent) => "assistant",
        _ => "service",
    };
    let values = json!({ "def": input.def, "conversions": input.conversions,
        "plan": plan.fingerprint });
    let p = ProposalInput {
        kind: Some(ProposalKind::TypeChange),
        type_key: key.to_string(),
        title: Some(match input.def.name.is_empty() {
            true => key.to_string(),
            false => input.def.name.clone(),
        }),
        values: values.as_object().cloned().unwrap_or_default(),
        base_version: Some(plan.base_version),
        origin: format!("{by}:{}", actor.user_id.unwrap_or_default()),
        routing: Routing {
            expires_in_s: Some(PROPOSAL_TTL_S),
            ..Default::default()
        },
        ..Default::default()
    };
    let id = match proposals::propose(db, org_id, &p).await? {
        Some(id) => id,
        // Asked before: open, or already decided.
        None => db
            .query_one_raw(stmt(
                "SELECT id FROM proposals WHERE org_id = $1 AND kind = 'type_change' \
                   AND type_key = $2 AND origin = $3 AND vals = $4 \
                 ORDER BY created_at DESC LIMIT 1",
                vec![org_id.into(), key.into(), p.origin.into(), values.into()],
            ))
            .await?
            .ok_or(OntologyError::NotFound)?
            .try_get("", "id")?,
    };
    proposals::get(db, org_id, id).await
}

/// A person accepts the change a machine asked for. The plan is computed again on the type
/// as it is: `seen` must be its fingerprint. `values` may only replace the `conversions`.
pub async fn accept(
    db: &DatabaseConnection,
    org_id: i64,
    who: &Reader<'_>,
    actor: &Actor,
    id: Uuid,
    d: &ProposalDecision,
) -> Result<ProposalView> {
    let user = match (actor.performer, actor.user_id) {
        (Some(Performer::Human), Some(user)) => user,
        _ => return Err(OntologyError::TypePerson),
    };
    let p = proposals::get(db, org_id, id).await?;
    match (p.kind, p.status) {
        (ProposalKind::TypeChange, ProposalStatus::Accepted) => return Ok(p),
        (ProposalKind::TypeChange, ProposalStatus::Proposed) => {}
        (ProposalKind::TypeChange, _) => return Err(OntologyError::ProposalDecided),
        _ => return Err(OntologyError::NotFound),
    }
    let mut values = p.values.clone();
    if let Some(given) = &d.values {
        if given.keys().any(|k| k != "conversions") {
            return Err(invalid("values", pnex_core::err_codes::FIELD_INVALID));
        }
        values.extend(given.clone());
    }
    let read = |k: &str| values.get(k).cloned().unwrap_or_default();
    let wrong = |f: &str| invalid(f, pnex_core::err_codes::FIELD_INVALID);
    let input = ObjectTypeInput {
        def: serde_json::from_value(read("def")).map_err(|_| wrong("values.def"))?,
        conversions: serde_json::from_value(read("conversions"))
            .map_err(|_| wrong("values.conversions"))?,
        expected_version: super::schema(db, org_id).await?.type_version(&p.type_key),
        // Whatever the effect, the person read the plan.
        plan: Some(d.seen.clone().ok_or(OntologyError::TypePlanRequired)?),
    };
    let prov = Provenance {
        source_ref: format!("proposal:{id}"),
        ai_generated: p.origin.starts_with("assistant:"),
        ai_model: None,
        approved_by: Some(user),
        approved_at: Some(chrono::Utc::now().to_rfc3339()),
    };
    let accepts = super::types::Accepts {
        id,
        actor,
        reason: d.reason.clone(),
        correction: d.values.clone().map(Value::Object),
    };
    let key = p.type_key.as_str();
    super::types::change(db, org_id, who, true, key, &prov, &input, Some(accepts)).await?;
    proposals::get(db, org_id, id).await
}
