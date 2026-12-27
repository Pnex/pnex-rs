//! Packs (D190): YAML bundles of object and link types. The server ships
//! reference packs; an org installs them (types created with `pack_key`),
//! upgrades them (a newer version appends type versions), and exports or
//! imports its own schema as a pack (as-code, D186).
//!
//! Installed types are the org's: editable locally (decision on question 4,
//! 2026-10-11); an upgrade appends the pack definition as a new version,
//! the local history staying readable. What the org added (properties,
//! actions, link attributes, source/target types) survives the upgrade
//! (2026-10-18): the pack wins on what it declares, the org keeps the rest.

use pnex_core::ontology::api::{
    LinkTypeInput, ObjectTypeInput, Pack, PackSettingView, PackSettingsInput, PackView,
    PageTemplate,
};
use pnex_core::ontology::conversion::{Breaking, Conversion, ConversionOp};
use pnex_core::ontology::type_plan::LockedType;
use pnex_core::ontology::{LinkTypeDef, Names, ObjectTypeDef, PropertyDef, TypeSet};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectionTrait, DatabaseConnection, EntityTrait, QueryFilter,
    QueryOrder, Set,
};
use serde_json::{Map, Value};
use uuid::Uuid;

use pnex_core::err_codes::FIELD_INVALID;

use super::convert::{links_of, objects_of};
use super::{invalid, link_types, schema, types, OntologyError, Result};
use crate::models::_entities::packs;

/// YAML documents are bounded before parsing.
pub const YAML_MAX_BYTES: usize = 256 * 1024;

const SHIPPED: &[&str] = &[
    include_str!("../../../packs/maintenance.yaml"),
    include_str!("../../../packs/maintenance_partners.yaml"),
    include_str!("../../../packs/investigation.yaml"),
    include_str!("../../../packs/media_coverage.yaml"),
    include_str!("../../../packs/companies.yaml"),
    include_str!("../../../packs/companies_fr.yaml"),
    include_str!("../../../packs/companies_ch.yaml"),
    include_str!("../../../packs/companies_mx.yaml"),
    include_str!("../../../packs/companies_ca.yaml"),
    include_str!("../../../packs/business_relations.yaml"),
    include_str!("../../../packs/code_map.yaml"),
    include_str!("../../../packs/web_presence.yaml"),
    include_str!("../../../packs/quali_watch.yaml"),
    include_str!("../../../packs/watch.yaml"),
    include_str!("../../../packs/prospecting_b2b.yaml"),
    include_str!("../../../packs/prospecting_b2b_fr.yaml"),
    include_str!("../../../packs/crm.yaml"),
    include_str!("../../../packs/contracts.yaml"),
    include_str!("../../../packs/markets.yaml"),
    include_str!("../../../packs/investment_thesis.yaml"),
    include_str!("../../../packs/world_events.yaml"),
    include_str!("../../../packs/prediction_markets.yaml"),
    include_str!("../../../packs/trading_accounts.yaml"),
    include_str!("../../../packs/consumer_prices.yaml"),
    include_str!("../../../packs/trade_flows.yaml"),
    include_str!("../../../packs/real_estate.yaml"),
    include_str!("../../../packs/labor_market_fr.yaml"),
    include_str!("../../../packs/market_attribution.yaml"),
    include_str!("../../../packs/software_supply.yaml"),
    include_str!("../../../packs/agent_ops.yaml"),
    include_str!("../../../packs/org_structure.yaml"),
    include_str!("../../../packs/data_catalog.yaml"),
    include_str!("../../../packs/detection.yaml"),
];

/// Parsed once per process: an install reads them for every type and link
/// it writes (display layer, D368), and parsing them each time made an
/// install take seconds.
static SHIPPED_PACKS: std::sync::LazyLock<Vec<Pack>> = std::sync::LazyLock::new(|| {
    let read: Vec<Pack> = SHIPPED
        .iter()
        .map(|y| {
            with_causal_settings(serde_saphyr::from_str(y).expect("shipped pack is valid YAML"))
        })
        .collect();
    let read: Vec<Pack> = read
        .iter()
        .map(|p| {
            with_constraints(p.clone(), &read)
                .unwrap_or_else(|k| panic!("pack {}: unknown constraint {k}", p.key))
        })
        .collect();
    read.iter()
        .map(|p| {
            with_interfaces(p.clone(), &read).unwrap_or_else(|e| panic!("pack {}: {e}", p.key))
        })
        .collect()
});

/// Copies into each property that cites a constraint (D1446) its kind, its
/// normalized form and, when the property has none, its texts. The constraint
/// comes from the pack or from a pack it requires. `Err` names an unknown one.
fn with_constraints(mut pack: Pack, others: &[Pack]) -> std::result::Result<Pack, String> {
    use pnex_core::ontology::PropertyDef;
    let mut known: Vec<PropertyDef> = pack.constraints.clone();
    for p in others.iter().filter(|p| pack.requires.contains(&p.key)) {
        known.extend(p.constraints.iter().cloned());
    }
    let apply = |prop: &mut PropertyDef| -> std::result::Result<(), String> {
        let Some(key) = prop.constraint.clone() else {
            return Ok(());
        };
        let c = known.iter().find(|c| c.key == key).ok_or(key)?;
        prop.kind = c.kind.clone();
        prop.normalize = c.normalize;
        prop.normalize_by = c.normalize_by.clone();
        if prop.colors.is_empty() {
            prop.colors = c.colors.clone();
        }
        if prop.labels.is_empty() {
            prop.labels = c.labels.clone();
        }
        if prop.description.is_empty() && prop.descriptions.is_empty() {
            prop.description = c.description.clone();
            prop.descriptions = c.descriptions.clone();
        }
        Ok(())
    };
    for t in &mut pack.types {
        t.properties.iter_mut().try_for_each(apply)?;
    }
    for l in &mut pack.link_types {
        l.attributes.iter_mut().try_for_each(apply)?;
    }
    for e in &mut pack.extends {
        e.properties.iter_mut().try_for_each(apply)?;
    }
    Ok(pack)
}

/// Completes what each type of the pack implements (D1443): every field mapped to a
/// property of its kind, and the interfaces they extend. The interfaces come from the pack
/// or a pack it requires; an interface key is never a type key. `Err` says what does not fit.
fn with_interfaces(mut pack: Pack, others: &[Pack]) -> std::result::Result<Pack, String> {
    use pnex_core::ontology::interface;
    let deps: Vec<&Pack> = others
        .iter()
        .filter(|p| pack.requires.contains(&p.key))
        .collect();
    let known: Vec<_> = pack
        .interfaces
        .iter()
        .chain(deps.iter().flat_map(|p| p.interfaces.iter()))
        .cloned()
        .collect();
    for i in &pack.interfaces {
        interface::check_def(i).map_err(|(f, _)| format!("interface {}: {f}", i.key))?;
        let taken = pnex_core::ontology::system_object_types()
            .iter()
            .any(|t| t.key == i.key)
            || others
                .iter()
                .chain([&pack])
                .any(|p| p.types.iter().any(|t| t.key == i.key));
        if taken {
            return Err(format!("interface {} is a type key", i.key));
        }
    }
    for t in pack.types.iter_mut().filter(|t| !t.implements.is_empty()) {
        interface::resolve(t, &known)?;
    }
    Ok(pack)
}

/// Each causal pair of a pack is two settings the org may set (D906):
/// its prior and its maximal gap in minutes.
fn with_causal_settings(mut pack: Pack) -> Pack {
    use pnex_core::ontology::api::{PackSetting, PackSettingKind};
    for pair in &pack.causal_pairs {
        let stem = pair.setting_stem();
        let label = format!("{} → {}", pair.cause.as_str(), pair.effect.as_str());
        let setting =
            |key: String, name: String, fr: String, default: f64, min: f64, max: f64| PackSetting {
                key,
                name,
                names: [("fr".to_string(), fr)].into_iter().collect(),
                description: String::new(),
                descriptions: Default::default(),
                kind: PackSettingKind::Number,
                default: default.into(),
                min: Some(min),
                max: Some(max),
                max_len: None,
            };
        let prior = setting(
            format!("{stem}_prior"),
            format!("Causal chain {label}: prior"),
            format!("Chaîne causale {label} : a priori"), // english-guard: allow (French name of a pack setting)
            pair.prior,
            0.0,
            1.0,
        );
        let max_gap = setting(
            format!("{stem}_max_gap_min"),
            format!("Causal chain {label}: maximal gap (minutes)"),
            format!("Chaîne causale {label} : écart maximal (minutes)"), // english-guard: allow (French name of a pack setting)
            f64::from(pair.max_gap_min),
            1.0,
            10_080.0,
        );
        // A serialized pack already has them.
        for s in [prior, max_gap] {
            if !pack.settings.iter().any(|o| o.key == s.key) {
                pack.settings.push(s);
            }
        }
    }
    pack
}

/// The causal pairs in force for the org (D906): those of its installed
/// packs, with the values it set.
pub async fn causal_pairs(
    db: &DatabaseConnection,
    org_id: i64,
) -> Result<Vec<pnex_core::rca::CausalPair>> {
    let settings = org_settings(db, org_id).await?;
    let mut out = Vec::new();
    for p in installed(db, org_id).await? {
        let value = |k: &str| {
            settings
                .get(&format!("{}.{k}", p.key))
                .and_then(Value::as_f64)
        };
        out.extend(p.causal_pairs.iter().map(|pair| pair.in_force(&value)));
    }
    Ok(out)
}

pub fn shipped() -> Vec<Pack> {
    SHIPPED_PACKS.clone()
}

/// A pack as stored by an import; `None` for a pack the server ships.
fn imported(definition: Option<Value>) -> std::result::Result<Option<Pack>, sea_orm::DbErr> {
    definition
        .map(serde_json::from_value)
        .transpose()
        .map_err(|e| sea_orm::DbErr::Json(e.to_string()))
}

/// The packs the org installed, as they are in force for it: the shipped ones
/// first, then those it imported.
pub async fn installed(
    db: &DatabaseConnection,
    org_id: i64,
) -> std::result::Result<Vec<Pack>, sea_orm::DbErr> {
    let rows = packs::Entity::find()
        .filter(packs::Column::OrgId.eq(org_id))
        .order_by_asc(packs::Column::Key)
        .all(db)
        .await?;
    let mut out: Vec<Pack> = shipped()
        .into_iter()
        .filter(|p| {
            rows.iter()
                .any(|r| r.key == p.key && r.definition.is_none())
        })
        .collect();
    for r in rows {
        out.extend(imported(r.definition)?);
    }
    Ok(out)
}

/// The pack `key` as in force for the org: the one it imported, else the one
/// the server ships, installed or not.
pub async fn in_force(
    db: &DatabaseConnection,
    org_id: i64,
    key: &str,
) -> std::result::Result<Option<Pack>, sea_orm::DbErr> {
    let row = packs::Entity::find()
        .filter(packs::Column::OrgId.eq(org_id))
        .filter(packs::Column::Key.eq(key))
        .one(db)
        .await?;
    let own = imported(row.and_then(|r| r.definition))?;
    Ok(own.or_else(|| shipped().into_iter().find(|p| p.key == key)))
}

pub fn parse(yaml: &str) -> Result<Pack> {
    if yaml.len() > YAML_MAX_BYTES {
        return Err(invalid(
            "yaml",
            format!(
                "{}:{YAML_MAX_BYTES}",
                pnex_core::err_codes::FIELD_MAX_LENGTH
            ),
        ));
    }
    let pack: Pack = serde_saphyr::from_str(yaml)
        .map_err(|_| invalid("yaml", pnex_core::err_codes::FIELD_INVALID))?;
    if !pnex_core::ontology::schema::valid_key(&pack.key)
        || pack.version.trim().is_empty()
        || pack.version.len() > 32
    {
        return Err(invalid("key", pnex_core::err_codes::FIELD_INVALID));
    }
    let pack = with_constraints(pack, &shipped())
        .map_err(|_| invalid("constraint", pnex_core::err_codes::FIELD_INVALID))?;
    let pack = with_interfaces(pack, &shipped())
        .map_err(|_| invalid("interfaces", pnex_core::err_codes::FIELD_INVALID))?;
    Ok(with_causal_settings(pack))
}

/// How the causal pairs of `pack` fared in the org's cases (D911).
async fn causal_stats(
    db: &DatabaseConnection,
    org_id: i64,
    pack: &Pack,
) -> Result<Vec<pnex_core::rca::PairStats>> {
    use pnex_core::rca::SignalKind;
    if pack.causal_pairs.is_empty() {
        return Ok(Vec::new());
    }
    let rows = db
        .query_all_raw(sea_orm::Statement::from_sql_and_values(
            sea_orm::DatabaseBackend::Postgres,
            "SELECT vals -> 'payload' AS payload, status FROM proposals \
             WHERE org_id = $1 AND kind = 'case_event' AND vals ->> 'detector' = $2 \
               AND status <> 'superseded'",
            vec![org_id.into(), super::cases::detect::CAUSAL_CHAIN.into()],
        ))
        .await?;
    let kind = |h: &Value, end: &str| {
        h.get(end)
            .and_then(|e| e.get("kind"))
            .and_then(Value::as_str)
            .and_then(SignalKind::parse)
    };
    let decided: Vec<_> = rows
        .iter()
        .filter_map(|r| {
            let payload: Value = r.try_get("", "payload").ok()?;
            let status: String = r.try_get("", "status").ok()?;
            let rules = payload
                .get("hops")?
                .as_array()?
                .iter()
                .filter_map(|h| Some((kind(h, "cause")?, kind(h, "effect")?)))
                .collect();
            let rank = payload.get("rank").and_then(Value::as_u64).unwrap_or(1) as u32;
            Some((rules, status == "accepted", rank))
        })
        .collect();
    Ok(pnex_core::rca::pair_stats(&pack.causal_pairs, &decided))
}

pub async fn list(db: &DatabaseConnection, org_id: i64) -> Result<Vec<PackView>> {
    let installed = packs::Entity::find()
        .filter(packs::Column::OrgId.eq(org_id))
        .all(db)
        .await?;
    let layers = layers(db, org_id).await?;
    let s = schema(db, org_id).await?;
    let owners = crate::services::ai_instructions::owners(db, org_id).await?;
    let mut out = Vec::new();
    let mut all = shipped();
    for own in installed.iter().filter_map(|i| i.definition.clone()) {
        let own = imported(Some(own))?;
        all.extend(own.filter(|o| !SHIPPED_PACKS.iter().any(|p| p.key == o.key)));
    }
    for p in all {
        let installed_version = installed
            .iter()
            .find(|i| i.key == p.key)
            .map(|i| i.version.clone());
        let blocked_by = if installed_version.as_deref() == Some(p.version.as_str()) {
            Vec::new()
        } else {
            conflicts(&s, &owners, &p)
        };
        let row = installed.iter().find(|i| i.key == p.key);
        let (breaking, locked) =
            match row.filter(|i| i.version != p.version && blocked_by.is_empty()) {
                Some(i) => {
                    let u = upgrade(db, org_id, &s, &last_shipped(i), &p).await?;
                    let locked = u.locked(db, org_id).await?;
                    (u.breaking, locked)
                }
                None => Default::default(),
            };
        // An import under a shipped key is in force until the shipped pack is installed again.
        let own = imported(row.and_then(|i| i.definition.clone()))?;
        let used = own.as_ref().unwrap_or(&p);
        let (settings, (kept, differs), causal_stats) = match installed_version {
            Some(_) => (
                settings_view(used, layers.get(&p.key).unwrap_or(&Value::Null)),
                edited(db, org_id, used).await?,
                causal_stats(db, org_id, used).await?,
            ),
            None => (Vec::new(), Default::default(), Vec::new()),
        };
        out.push(PackView {
            revision: settings_revision(&settings),
            descriptions: p.descriptions.clone(),
            names: p.names.clone(),
            installed_version,
            settings,
            kept,
            differs,
            causal_stats,
            retired: Vec::new(),
            blocked_by,
            breaking,
            locked,
            key: p.key,
            name: p.name,
            version: p.version,
            description: p.description,
        });
    }
    Ok(out)
}

/// The pack's functions, flows and import copies the org edited since the pack
/// wrote them (D368, D424): they keep the org's version at an upgrade. One
/// of the same name the pack never wrote is the org's own, not listed.
/// The copies of its imports come with the fields the org changed (D1050).
async fn edited(
    db: &DatabaseConnection,
    org_id: i64,
    pack: &Pack,
) -> Result<(Vec<String>, std::collections::BTreeMap<String, Vec<String>>)> {
    let imports = super::imports::kept(db, org_id, pack).await?;
    let mut out = automation_edited(db, org_id, pack).await?;
    out.extend(imports.iter().map(|(n, _)| n.clone()));
    Ok((out, imports.into_iter().collect()))
}

/// The org's saved version differs from the pack's function: code or
/// declared interface (D497: ports live outside the code).
fn pack_function_differs(
    f: &pnex_core::ontology::api::PackFunction,
    code: &str,
    inputs: &Value,
    outputs: &Value,
) -> bool {
    let same = |saved: &Value, shipped: Value| *saved == shipped;
    f.code != code
        || !same(inputs, serde_json::to_value(&f.inputs).unwrap_or_default())
        || !same(
            outputs,
            serde_json::to_value(&f.outputs).unwrap_or_default(),
        )
}

async fn automation_edited(
    db: &DatabaseConnection,
    org_id: i64,
    pack: &Pack,
) -> Result<Vec<String>> {
    if pack.functions.is_empty() && pack.flows.is_empty() {
        return Ok(Vec::new());
    }
    let names = |it: Vec<&str>| Value::from(it.into_iter().map(str::trim).collect::<Vec<_>>());
    let note = format!("pack {} ", pack.key);
    let rows = db
        .query_all_raw(sea_orm::Statement::from_sql_and_values(
            sea_orm::DatabaseBackend::Postgres,
            "SELECT f.name, l.code, l.inputs, l.outputs FROM functions f \
             JOIN LATERAL (SELECT code, inputs, outputs, note FROM function_versions v WHERE v.function_id = f.id \
                           ORDER BY version_number DESC LIMIT 1) l ON true \
             WHERE f.org_id = $1 AND f.name IN (SELECT jsonb_array_elements_text($2)) \
               AND left(coalesce(l.note, ''), length($3)) <> $3 \
               AND EXISTS (SELECT 1 FROM function_versions v WHERE v.function_id = f.id \
                           AND left(v.note, length($3)) = $3)",
            vec![
                org_id.into(),
                names(pack.functions.iter().map(|f| f.name.as_str()).collect()).into(),
                note.into(),
            ],
        ))
        .await?;
    let mut out: Vec<String> = rows
        .iter()
        .filter_map(|r| {
            let name: String = r.try_get("", "name").ok()?;
            let code: String = r.try_get("", "code").ok()?;
            let inputs: Value = r.try_get("", "inputs").ok()?;
            let outputs: Value = r.try_get("", "outputs").ok()?;
            let f = pack.functions.iter().find(|f| f.name.trim() == name)?;
            pack_function_differs(f, &code, &inputs, &outputs).then_some(name)
        })
        .collect();
    let rows = db
        .query_all_raw(sea_orm::Statement::from_sql_and_values(
            sea_orm::DatabaseBackend::Postgres,
            "SELECT f.name FROM flows f \
             JOIN LATERAL (SELECT split_part(source_ref, '@', 1) AS src FROM flow_versions v \
                           WHERE v.flow_id = f.id ORDER BY version_number DESC LIMIT 1) l ON true \
             WHERE f.org_id = $1 AND f.name IN (SELECT jsonb_array_elements_text($2)) \
               AND l.src <> $3 \
               AND EXISTS (SELECT 1 FROM flow_versions v WHERE v.flow_id = f.id \
                           AND split_part(v.source_ref, '@', 1) = $3)",
            vec![
                org_id.into(),
                names(pack.flows.iter().map(|f| f.name.as_str()).collect()).into(),
                format!("pack:{}", pack.key).into(),
            ],
        ))
        .await?;
    out.extend(rows.iter().filter_map(|r| r.try_get("", "name").ok()));
    Ok(out)
}

/// The pack's version of the org's edited functions and flows `names`
/// (D368): a new version over the org's, which stays in the history.
pub async fn take(
    db: &DatabaseConnection,
    org_id: i64,
    user_id: Option<i64>,
    key: &str,
    input: &pnex_core::ontology::api::PackTakeInput,
) -> Result<PackView> {
    let pack = in_force(db, org_id, key)
        .await?
        .ok_or(OntologyError::NotFound)?;
    let installed = packs::Entity::find()
        .filter(packs::Column::OrgId.eq(org_id))
        .filter(packs::Column::Key.eq(key))
        .one(db)
        .await?
        .ok_or(OntologyError::NotFound)?;
    // Taking an older pack's code would undo the upgrade it never had.
    if installed.version != pack.version {
        return Err(invalid("version", FIELD_INVALID));
    }
    let (edited, _) = edited(db, org_id, &pack).await?;
    for (i, n) in input.names.iter().enumerate() {
        if !edited.contains(n) {
            return Err(invalid(format!("names.{i}"), FIELD_INVALID));
        }
    }
    super::imports::install_copies(db, org_id, &pack, &input.names).await?;
    install_automation(db, org_id, user_id, &pack, &input.names).await?;
    list(db, org_id)
        .await?
        .into_iter()
        .find(|p| p.key == key)
        .ok_or(OntologyError::NotFound)
}

/// The org's layer of each installed pack (D368): its own setting values.
async fn layers(db: &DatabaseConnection, org_id: i64) -> Result<Map<String, Value>> {
    Ok(db
        .query_all_raw(sea_orm::Statement::from_sql_and_values(
            sea_orm::DatabaseBackend::Postgres,
            "SELECT key, settings FROM packs WHERE org_id = $1",
            vec![org_id.into()],
        ))
        .await?
        .iter()
        .filter_map(|r| Some((r.try_get("", "key").ok()?, r.try_get("", "settings").ok()?)))
        .collect())
}

/// The pack's settings with the value in force: the org's, else the pack's.
/// Digest of the values the org set.
fn settings_revision(settings: &[PackSettingView]) -> String {
    let own: Vec<_> = settings
        .iter()
        .filter(|s| s.overridden)
        .map(|s| (&s.def.key, &s.value))
        .collect();
    crate::services::item_revision::of(&own)
}

pub fn settings_view(pack: &Pack, layer: &Value) -> Vec<PackSettingView> {
    pack.settings
        .iter()
        .map(|s| {
            let own = layer.get(&s.key).filter(|v| !v.is_null());
            PackSettingView {
                def: s.clone(),
                value: own.cloned().unwrap_or_else(|| s.default.clone()),
                overridden: own.is_some(),
            }
        })
        .collect()
}

/// Every setting in force for the org, keyed `<pack>.<key>`: what pack
/// functions read with `pack_setting` (stamped at deploy).
pub async fn org_settings(db: &DatabaseConnection, org_id: i64) -> Result<Map<String, Value>> {
    let layers = layers(db, org_id).await?;
    let mut out = Map::new();
    for p in installed(db, org_id).await? {
        let Some(layer) = layers.get(&p.key) else {
            continue;
        };
        for s in settings_view(&p, layer) {
            out.insert(format!("{}.{}", p.key, s.def.key), s.value);
        }
    }
    Ok(out)
}

/// One setting in force for the org (`<pack>.<key>`); `None` when the pack
/// is not installed or does not declare it.
pub async fn setting_value<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    key: &str,
) -> std::result::Result<Option<Value>, sea_orm::DbErr> {
    let Some((pack_key, setting)) = key.split_once('.') else {
        return Ok(None);
    };
    let Some(row) = db
        .query_one_raw(sea_orm::Statement::from_sql_and_values(
            sea_orm::DatabaseBackend::Postgres,
            "SELECT settings, definition FROM packs WHERE org_id = $1 AND key = $2",
            vec![org_id.into(), pack_key.into()],
        ))
        .await?
    else {
        return Ok(None);
    };
    let own = imported(row.try_get("", "definition")?)?;
    let Some(pack) = own.or_else(|| shipped().into_iter().find(|p| p.key == pack_key)) else {
        return Ok(None);
    };
    let layer: Value = row.try_get("", "settings").unwrap_or(Value::Null);
    Ok(settings_view(&pack, &layer)
        .into_iter()
        .find(|s| s.def.key == setting)
        .map(|s| s.value))
}

/// The shipped definition of a property `pack` owns in `scope`
/// (`type:<key>`, its extensions included, or `link:<key>`).
fn shipped_property(pack: &Pack, scope: &str, prop: &str) -> Option<PropertyDef> {
    let find = |props: &[PropertyDef]| props.iter().find(|p| p.key == prop).cloned();
    if let Some(t) = scope.strip_prefix("type:") {
        pack.types
            .iter()
            .find(|d| d.key == t)
            .and_then(|d| find(&d.properties))
            .or_else(|| {
                pack.extends
                    .iter()
                    .find(|e| e.type_key == t)
                    .and_then(|e| find(&e.properties))
            })
    } else {
        let l = scope.strip_prefix("link:")?;
        pack.link_types
            .iter()
            .find(|d| d.key == l)
            .and_then(|d| find(&d.attributes))
    }
}

/// The description and its translations `pack` ships for the type or link type `scope`.
fn shipped_meaning<'a>(pack: &'a Pack, scope: &str) -> Option<(&'a str, &'a Names)> {
    if let Some(t) = scope.strip_prefix("type:") {
        let d = pack.types.iter().find(|d| d.key == t)?;
        return Some((&d.description, &d.descriptions));
    }
    let l = scope.strip_prefix("link:")?;
    let d = pack.link_types.iter().find(|d| d.key == l)?;
    Some((&d.description, &d.descriptions))
}

/// The description the org wrote in place of the pack's (D1220). An empty one is no
/// override: it is mostly a type saved before its pack described it.
fn meaning_diff(org: (&str, &Names), pack: (&str, &Names)) -> Option<Map<String, Value>> {
    (!org.0.trim().is_empty() && org != pack).then(|| {
        Map::from_iter([
            ("description".to_string(), Value::from(org.0)),
            (
                "descriptions".to_string(),
                serde_json::to_value(org.1).unwrap_or_default(),
            ),
        ])
    })
}

/// The icon and colour the org chose for a type of the pack (cases.md D1511); `null` for
/// a colour it removed.
fn look_diff(org: &ObjectTypeDef, pack: &ObjectTypeDef) -> Map<String, Value> {
    let mut d = Map::new();
    if org.icon != pack.icon {
        d.insert("icon".into(), Value::from(org.icon.clone()));
    }
    if org.color != pack.color {
        d.insert("color".into(), json_or_null(&org.color));
    }
    d
}

fn json_or_null(v: &Option<String>) -> Value {
    v.clone().map_or(Value::Null, Value::String)
}

/// The org's icon and colour laid over the pack's (D1511).
fn apply_look(entry: Option<&Value>, def: &mut ObjectTypeDef) {
    let Some(e) = entry else { return };
    if let Some(icon) = e.get("icon").and_then(Value::as_str) {
        def.icon = icon.to_string();
    }
    if let Some(c) = e.get("color") {
        def.color = c
            .as_str()
            .filter(|c| pnex_core::ontology::TYPE_COLORS.contains(c))
            .map(str::to_string);
    }
}

/// The org's description laid over the pack's (D1220).
fn apply_meaning(entry: Option<&Value>, description: &mut String, descriptions: &mut Names) {
    let Some(text) = entry
        .and_then(|e| e.get("description"))
        .and_then(Value::as_str)
    else {
        return;
    };
    *description = text.to_string();
    *descriptions = entry
        .and_then(|e| serde_json::from_value(e.get("descriptions")?.clone()).ok())
        .unwrap_or_default();
}

/// What the org changed of a shipped property: its description, and the labels and
/// colours of an enum (D370) that differ from the pack's, `null` for one the org
/// removed; `None` when nothing.
fn display_diff(org: &PropertyDef, pack: &PropertyDef) -> Option<Value> {
    let mut labels: Map<String, Value> = org
        .labels
        .iter()
        .filter(|(v, n)| pack.labels.get(*v) != Some(*n))
        .map(|(v, n)| (v.clone(), serde_json::to_value(n).unwrap_or_default()))
        .collect();
    labels.extend(
        pack.labels
            .keys()
            .filter(|v| !org.labels.contains_key(*v))
            .map(|v| (v.clone(), Value::Null)),
    );
    let mut colors: Map<String, Value> = org
        .colors
        .iter()
        .filter(|(v, c)| pack.colors.get(*v) != Some(*c))
        .map(|(v, c)| (v.clone(), Value::String(c.clone())))
        .collect();
    colors.extend(
        pack.colors
            .keys()
            .filter(|v| !org.colors.contains_key(*v))
            .map(|v| (v.clone(), Value::Null)),
    );
    let mut diff = meaning_diff(
        (&org.description, &org.descriptions),
        (&pack.description, &pack.descriptions),
    )
    .unwrap_or_default();
    if !labels.is_empty() || !colors.is_empty() {
        diff.insert("labels".into(), Value::Object(labels));
        diff.insert("colors".into(), Value::Object(colors));
    }
    (!diff.is_empty()).then_some(Value::Object(diff))
}

/// Records in the owning pack's org layer the descriptions the org wrote for `scope`
/// and its properties (D1220; `meaning` is the one of `scope`), the icon and colour of a
/// type (`look`, cases.md D1511), and the labels and colours it set on the enum properties
/// (D370), so that an upgrade of the pack keeps them. Called by every write of a type or
/// link type; a property no installed pack ships is the org's own and needs nothing.
#[allow(clippy::too_many_arguments)]
pub async fn record_display(
    db: &DatabaseConnection,
    org_id: i64,
    scope: &str,
    owner: Option<&str>,
    meaning: (&str, &Names),
    look: Option<&ObjectTypeDef>,
    props: &[PropertyDef],
) -> Result<()> {
    let mut by_pack: std::collections::BTreeMap<String, Vec<&PropertyDef>> = Default::default();
    if let Some(o) = owner {
        by_pack.entry(o.to_string()).or_default();
    }
    for p in props {
        if let Some(k) = p.pack.as_deref().or(owner) {
            by_pack.entry(k.to_string()).or_default().push(p);
        }
    }
    for (key, props) in by_pack {
        let Some(pack) = in_force(db, org_id, &key).await? else {
            continue;
        };
        let row = db
            .query_one_raw(sea_orm::Statement::from_sql_and_values(
                sea_orm::DatabaseBackend::Postgres,
                "SELECT display FROM packs WHERE org_id = $1 AND key = $2",
                vec![org_id.into(), key.clone().into()],
            ))
            .await?;
        let Some(mut layer) = row
            .and_then(|r| r.try_get::<Value>("", "display").ok())
            .map(|v| v.as_object().cloned().unwrap_or_default())
        else {
            continue;
        };
        let before = layer.clone();
        if owner == Some(key.as_str()) {
            let mut d = shipped_meaning(&pack, scope)
                .and_then(|s| meaning_diff(meaning, s))
                .unwrap_or_default();
            let shipped = scope
                .strip_prefix("type:")
                .and_then(|t| pack.types.iter().find(|d| d.key == t));
            if let (Some(org), Some(pack)) = (look, shipped) {
                d.extend(look_diff(org, pack));
            }
            match d.is_empty() {
                false => layer.insert(scope.to_string(), Value::Object(d)),
                true => layer.remove(scope),
            };
        }
        for p in props {
            let Some(shipped) = shipped_property(&pack, scope, &p.key) else {
                continue;
            };
            let at = format!("{scope}/{}", p.key);
            match display_diff(p, &shipped) {
                Some(d) => layer.insert(at, d),
                None => layer.remove(&at),
            };
        }
        if layer != before {
            db.execute_raw(sea_orm::Statement::from_sql_and_values(
                sea_orm::DatabaseBackend::Postgres,
                "UPDATE packs SET display = $3, updated_at = now() WHERE org_id = $1 AND key = $2",
                vec![org_id.into(), key.into(), Value::Object(layer).into()],
            ))
            .await?;
        }
    }
    Ok(())
}

/// The org's descriptions (D1220), labels and colours (D370) laid over the pack's, `null`
/// removing a label or a colour of the pack; a value the pack no longer has is dropped.
fn apply_display(layer: &Value, scope: &str, props: &mut [PropertyDef]) {
    for p in props.iter_mut() {
        let Some(d) = layer.get(format!("{scope}/{}", p.key)) else {
            continue;
        };
        apply_meaning(Some(d), &mut p.description, &mut p.descriptions);
        let pnex_core::ontology::PropertyKind::Enum { values } = &p.kind else {
            continue;
        };
        let values = values.clone();
        for (v, n) in d
            .get("labels")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
        {
            if !values.contains(v) {
                continue;
            }
            if n.is_null() {
                p.labels.remove(v);
            } else if let Ok(n) = serde_json::from_value(n.clone()) {
                p.labels.insert(v.clone(), n);
            }
        }
        for (v, c) in d
            .get("colors")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
        {
            if !values.contains(v) {
                continue;
            }
            match c.as_str() {
                Some(c) => p.colors.insert(v.clone(), c.to_string()),
                None => p.colors.remove(v),
            };
        }
    }
}

/// The org's display layer of `pack_key` (D370), `{}` when not installed.
async fn display_layer(db: &DatabaseConnection, org_id: i64, pack_key: &str) -> Result<Value> {
    Ok(db
        .query_one_raw(sea_orm::Statement::from_sql_and_values(
            sea_orm::DatabaseBackend::Postgres,
            "SELECT display FROM packs WHERE org_id = $1 AND key = $2",
            vec![org_id.into(), pack_key.into()],
        ))
        .await?
        .and_then(|r| r.try_get::<Value>("", "display").ok())
        .unwrap_or_else(|| serde_json::json!({})))
}

/// Sets the org's values for settings of an installed pack; `null` returns
/// one to the pack's default. Unknown keys and wrong values are refused.
/// Revision of the settings of an installed pack, as `list` gives it.
pub async fn revision(db: &DatabaseConnection, org_id: i64, key: &str) -> Result<String> {
    let pack = in_force(db, org_id, key)
        .await?
        .ok_or(OntologyError::NotFound)?;
    let layer = layers(db, org_id)
        .await?
        .remove(key)
        .ok_or(OntologyError::NotFound)?;
    Ok(settings_revision(&settings_view(&pack, &layer)))
}

pub async fn set_settings(
    db: &DatabaseConnection,
    org_id: i64,
    key: &str,
    input: &PackSettingsInput,
) -> Result<PackView> {
    let pack = in_force(db, org_id, key)
        .await?
        .ok_or(OntologyError::NotFound)?;
    let mut layer = match layers(db, org_id).await?.remove(key) {
        Some(Value::Object(m)) => m,
        Some(_) => Map::new(),
        None => return Err(OntologyError::NotFound),
    };
    for (k, v) in &input.values {
        let Some(def) = pack.settings.iter().find(|s| &s.key == k) else {
            return Err(invalid(format!("values.{k}"), FIELD_INVALID));
        };
        if v.is_null() {
            layer.remove(k);
            continue;
        }
        if let Some(code) = def.check(v) {
            return Err(invalid(format!("values.{k}"), code));
        }
        layer.insert(k.clone(), v.clone());
    }
    let layer = Value::Object(layer);
    db.execute_raw(sea_orm::Statement::from_sql_and_values(
        sea_orm::DatabaseBackend::Postgres,
        "UPDATE packs SET settings = $3, updated_at = now() WHERE org_id = $1 AND key = $2",
        vec![org_id.into(), key.into(), layer.clone().into()],
    ))
    .await?;
    list(db, org_id)
        .await?
        .into_iter()
        .find(|p| p.key == key)
        .ok_or(OntologyError::NotFound)
}

/// Page templates of the packs the org installed.
pub async fn page_templates(db: &DatabaseConnection, org_id: i64) -> Result<Vec<PageTemplate>> {
    let packs = installed(db, org_id).await?;
    Ok(packs.into_iter().flat_map(|p| p.page_templates).collect())
}

/// Hierarchies (D305) of the packs the org installed.
pub async fn hierarchies(
    db: &DatabaseConnection,
    org_id: i64,
) -> Result<Vec<pnex_core::ontology::api::Hierarchy>> {
    let packs = installed(db, org_id).await?;
    Ok(packs.into_iter().flat_map(|p| p.hierarchies).collect())
}

/// Checks what an imported pack brings beside its schema: the tests of the
/// server do it for a shipped one. A template and a hierarchy are read by key
/// alone, so a key another installed pack holds is refused.
fn check_imported(s: &super::OrgSchema, others: &[Pack], pack: &Pack) -> Result<()> {
    let key = |at: String, key: &str, mut taken: Box<dyn Iterator<Item = &String> + '_>| {
        if !pnex_core::ontology::schema::valid_key(key) {
            return Err(invalid(at, FIELD_INVALID));
        }
        match taken.any(|k| k == key) {
            true => Err(invalid(at, "duplicate")),
            false => Ok(()),
        }
    };
    for (i, t) in pack.page_templates.iter().enumerate() {
        let other = others.iter().flat_map(|p| &p.page_templates);
        let taken = other.chain(&pack.page_templates[..i]).map(|o| &o.key);
        key(format!("page_templates.{i}.key"), &t.key, Box::new(taken))?;
        if t.name.trim().is_empty() {
            let at = format!("page_templates.{i}.name");
            return Err(invalid(at, pnex_core::err_codes::FIELD_REQUIRED));
        }
    }
    let known = |l: &str| s.link_type(l).is_some() || pack.link_types.iter().any(|d| d.key == l);
    for (i, h) in pack.hierarchies.iter().enumerate() {
        let other = others.iter().flat_map(|p| &p.hierarchies);
        let taken = other.chain(&pack.hierarchies[..i]).map(|o| &o.key);
        key(format!("hierarchies.{i}.key"), &h.key, Box::new(taken))?;
        if !h.steps.iter().chain(&h.up).all(|step| known(&step.link)) {
            return Err(invalid(format!("hierarchies.{i}.steps"), FIELD_INVALID));
        }
    }
    for (i, d) in pack.settings.iter().enumerate() {
        let taken = pack.settings[..i].iter().map(|o| &o.key);
        key(format!("settings.{i}.key"), &d.key, Box::new(taken))?;
        if let Some(token) = d.check(&d.default) {
            return Err(invalid(format!("settings.{i}.default"), token));
        }
    }
    for (i, q) in pack.queries.iter().enumerate() {
        let taken = pack.queries[..i].iter().map(|o| &o.key);
        key(format!("queries.{i}.key"), &q.key, Box::new(taken))?;
        if let Some(v) = q.violations().first() {
            let (field, token) = v.split_once(' ').unwrap_or((v, FIELD_INVALID));
            return Err(invalid(format!("queries.{i}.{field}"), token));
        }
    }
    Ok(())
}

/// Checks the whole pack against the org schema plus its own types before
/// any write, so a pack does not stop halfway on a validation error.
fn check(s: &super::OrgSchema, pack: &Pack) -> Result<()> {
    // A link end may name an interface (D1443) the org or the pack declares.
    let known = |k: &str| {
        s.knows(k)
            || s.is_interface(k)
            || pack
                .types
                .iter()
                .any(|t| t.key == k || t.implements.contains_key(k))
    };
    for (i, t) in pack.types.iter().enumerate() {
        t.check(&known)
            .map_err(|(f, tok)| invalid(format!("types.{i}.{f}"), tok))?;
    }
    for (i, l) in pack.link_types.iter().enumerate() {
        l.check(&known)
            .map_err(|(f, tok)| invalid(format!("link_types.{i}.{f}"), tok))?;
        // A hop names a link type of the org or of the pack, declared before it (D1451).
        let earlier = |k: &str| {
            pack.link_types[..i]
                .iter()
                .find(|d| d.key == k)
                .cloned()
                .or_else(|| s.link_type(k).cloned())
        };
        super::composed::check_path(l, earlier).map_err(|_| {
            invalid(
                format!("link_types.{i}.path"),
                pnex_core::err_codes::FIELD_INVALID,
            )
        })?;
    }
    for i in 0..pack.extends.len() {
        extended_properties(s, pack, i)?;
    }
    for scope in pack.conversions.keys() {
        let named = match scope.split_once(':') {
            Some(("type", k)) => {
                pack.types.iter().any(|t| t.key == k)
                    || pack.extends.iter().any(|e| e.type_key == k)
            }
            Some(("link", k)) => pack.link_types.iter().any(|l| l.key == k),
            _ => false,
        };
        if !named {
            return Err(invalid(format!("conversions.{scope}"), FIELD_INVALID));
        }
    }
    use pnex_core::ai_instructions::{body_error, name_error, template_error};
    for (i, n) in pack.instructions.iter().enumerate() {
        let twice = pack.instructions[..i].iter().any(|o| o.name == n.name);
        let found = name_error(&n.name)
            .or(twice.then_some("duplicate"))
            .map(|t| ("name", t.to_string()))
            .or_else(|| body_error(&n.body).map(|t| ("body", t.to_string())))
            .or_else(|| template_error(n.kind, &n.body, &n.params));
        if let Some((f, tok)) = found {
            return Err(invalid(format!("instructions.{i}.{f}"), tok));
        }
    }
    Ok(())
}

/// Names of the org's instructions, with their kind and the pack that wrote them.
type InstructionOwners = std::collections::BTreeMap<String, (String, Option<String>)>;

/// Keys of the pack's types and link types, and names of its instructions, the org holds
/// as its own or under another pack, sorted: they block its install (D1159, D1176). A key
/// of a pack that now builds on this one is taken over, not a conflict (D363).
fn conflicts(s: &super::OrgSchema, owners: &InstructionOwners, pack: &Pack) -> Vec<String> {
    let taken = |owner: Option<&String>| {
        owner.map(String::as_str) != Some(pack.key.as_str())
            && !owner.is_some_and(|o| hands_over(o, &pack.key))
    };
    let types = pack.types.iter().filter_map(|t| {
        let (_, _, owner) = s.types.iter().find(|(d, _, _)| d.key == t.key)?;
        taken(owner.as_ref()).then(|| t.key.clone())
    });
    let links = pack.link_types.iter().filter_map(|l| {
        let (_, _, owner) = s.links.iter().find(|(d, _, _)| d.key == l.key)?;
        taken(owner.as_ref()).then(|| l.key.clone())
    });
    let instructions = pack.instructions.iter().filter_map(|n| {
        let (kind, owner) = owners.get(&n.name)?;
        (kind != n.kind.as_str() || taken(owner.as_ref())).then(|| n.name.clone())
    });
    let mut keys: Vec<String> = types.chain(links).chain(instructions).collect();
    keys.sort();
    keys
}

/// Installs or upgrades a pack in the org. Types and link types the org
/// already has under the same key are versioned when they come from this
/// pack, refused (409, with their keys) when they are the org's own.
pub async fn install(
    db: &DatabaseConnection,
    org_id: i64,
    user_id: Option<i64>,
    pack: &Pack,
) -> Result<PackView> {
    // One install at a time per org: two at once raced on the type keys
    // (409 for the loser) although the second had nothing to do.
    use crate::services::db_lock::{ns, TenantLock};
    let lock = TenantLock::acquire(
        db,
        ns::ONTOLOGY_PACK,
        org_id,
        std::time::Duration::from_secs(30),
    )
    .await?;
    let out = install_locked(db, org_id, user_id, pack).await;
    lock.release().await;
    out
}

/// Same version already installed: nothing to do (no duplicate versions). A pack
/// imported before its definition was kept is installed again, once.
fn in_place(row: &packs::Model, pack: &Pack) -> bool {
    row.version == pack.version
        && (row.definition.is_some() || SHIPPED_PACKS.iter().any(|s| s.key == row.key))
}

async fn install_locked(
    db: &DatabaseConnection,
    org_id: i64,
    user_id: Option<i64>,
    pack: &Pack,
) -> Result<PackView> {
    let own = !SHIPPED_PACKS.contains(pack);
    let installed = packs::Entity::find()
        .filter(packs::Column::OrgId.eq(org_id))
        .filter(packs::Column::Key.eq(&pack.key))
        .one(db)
        .await?;
    if installed.as_ref().is_some_and(|p| in_place(p, pack)) {
        return Ok(PackView {
            descriptions: pack.descriptions.clone(),
            names: pack.names.clone(),
            key: pack.key.clone(),
            name: pack.name.clone(),
            version: pack.version.clone(),
            description: pack.description.clone(),
            installed_version: Some(pack.version.clone()),
            settings: Vec::new(),
            revision: String::new(),
            kept: Vec::new(),
            differs: Default::default(),
            causal_stats: Vec::new(),
            retired: Vec::new(),
            blocked_by: Vec::new(),
            breaking: Vec::new(),
            locked: Vec::new(),
        });
    }
    let before = installed.as_ref().map(last_shipped).unwrap_or_default();
    let mut retired = Vec::new();
    // A pack is written against the shipped version of what it builds on:
    // an older dependency is upgraded first (a no-op when it is current).
    for key in &pack.requires {
        match shipped().into_iter().find(|p| &p.key == key) {
            Some(dep) => {
                Box::pin(install_locked(db, org_id, user_id, &dep)).await?;
            }
            None => {
                let present = packs::Entity::find()
                    .filter(packs::Column::OrgId.eq(org_id))
                    .filter(packs::Column::Key.eq(key))
                    .one(db)
                    .await?
                    .is_some();
                if !present {
                    return Err(invalid("requires", pnex_core::err_codes::FIELD_INVALID));
                }
            }
        }
    }
    let s = schema(db, org_id).await?;
    check(&s, pack)?;
    if own {
        let mut others = self::installed(db, org_id).await?;
        others.retain(|p| p.key != pack.key);
        check_imported(&s, &others, pack)?;
    }
    let definition = own.then(|| serde_json::json!(pack));
    let owners = crate::services::ai_instructions::owners(db, org_id).await?;
    let keys = conflicts(&s, &owners, pack);
    if !keys.is_empty() {
        return Err(OntologyError::PackKeysTaken { keys });
    }
    // Before the first write: an upgrade stopped halfway would mix two versions.
    let upgrade = upgrade(db, org_id, &s, &before, pack).await?;
    let locked = upgrade.locked(db, org_id).await?;
    if !locked.is_empty() {
        return Err(OntologyError::TypeLocked { types: locked });
    }
    if !upgrade.breaking.is_empty() {
        let breaking = upgrade.breaking;
        return Err(OntologyError::TypeBreaking { breaking });
    }
    // Before the types: `record_display` compares what is written to the pack in force.
    if let Some(row) = installed {
        let mut am: packs::ActiveModel = row.into();
        am.definition = Set(definition.clone());
        am.update(db).await?;
    }
    let display = display_layer(db, org_id, &pack.key).await?;
    // Create the missing types first with an empty schema so that types of
    // the pack may reference each other, then write every definition.
    for t in &pack.types {
        if s.object_type(&t.key).is_none() {
            let stub = ObjectTypeDef {
                may_contain: None,
                may_be_contained_in: None,
                properties: Vec::new(),
                actions: Vec::new(),
                times: Default::default(),
                clues: Vec::new(),
                derived: Vec::new(),
                implements: Default::default(),
                ..t.clone()
            };
            types::create(
                db,
                org_id,
                &pnex_core::provenance::Provenance::source(format!(
                    "pack:{}@{}",
                    pack.key, pack.version
                )),
                &stub,
                Some(&pack.key),
            )
            .await?;
        }
    }
    for t in &pack.types {
        let owner = s
            .types
            .iter()
            .find(|(d, _, _)| d.key == t.key)
            .and_then(|(_, _, p)| p.clone());
        if owner.is_some_and(|o| o != pack.key) {
            types::set_pack(db, org_id, &t.key, &pack.key).await?;
        }
        let current = types::get(db, org_id, &t.key).await?.version;
        let def = upgraded_type(db, org_id, &s, &before, &display, pack, t, &mut retired).await?;
        let conversions = match s.object_type(&t.key) {
            Some(local) => conversions_of(
                pack,
                &format!("type:{}", t.key),
                &before,
                &local.properties,
                &t.properties,
            ),
            None => Vec::new(),
        };
        types::update(
            db,
            org_id,
            &t.key,
            &pnex_core::provenance::Provenance::source(format!(
                "pack:{}@{}",
                pack.key, pack.version
            )),
            &ObjectTypeInput {
                def,
                expected_version: Some(current),
                conversions,
                plan: None,
            },
        )
        .await?;
    }
    install_extensions(db, org_id, pack, &mut retired).await?;
    for l in &pack.link_types {
        install_link(db, org_id, &s, pack, l, &before, &mut retired).await?;
    }
    super::imports::install_copies(db, org_id, pack, &[]).await?;
    install_connectors(db, org_id, user_id, pack).await?;
    install_agents(db, org_id, user_id, pack).await?;
    install_instructions(db, org_id, user_id, pack).await?;
    install_automation(db, org_id, user_id, pack, &[]).await?;
    drop_unshipped_flows(db, org_id, pack).await?;
    for app in &pack.apps {
        crate::services::apps::install_shipped(db, org_id, user_id, app, &pnex_core::provenance::Provenance::source(format!("pack:{}@{}", pack.key, pack.version)))
            .await
            .map_err(|e| {
                tracing::error!(pack = %pack.key, app = %app.key, error = %e, "shipped application refused");
                invalid(format!("apps.{}", app.key), pnex_core::err_codes::FIELD_INVALID)
            })?;
    }
    let (kept, differs) = edited(db, org_id, pack).await?;
    let row = packs::Entity::find()
        .filter(packs::Column::OrgId.eq(org_id))
        .filter(packs::Column::Key.eq(&pack.key))
        .one(db)
        .await?;
    match row {
        Some(r) => {
            let mut am: packs::ActiveModel = r.into();
            am.version = Set(pack.version.clone());
            am.history = Set(pack.history);
            am.installed_by = Set(user_id);
            am.shipped_properties = Set(Some(shipped_properties(pack)));
            am.updated_at = Set(chrono::Utc::now().into());
            am.update(db).await?;
        }
        None => {
            packs::ActiveModel {
                id: Set(Uuid::new_v4()),
                org_id: Set(org_id),
                key: Set(pack.key.clone()),
                version: Set(pack.version.clone()),
                history: Set(pack.history),
                installed_by: Set(user_id),
                shipped_properties: Set(Some(shipped_properties(pack))),
                definition: Set(definition),
                ..Default::default()
            }
            .insert(db)
            .await?;
        }
    }
    Ok(PackView {
        descriptions: pack.descriptions.clone(),
        names: pack.names.clone(),
        key: pack.key.clone(),
        name: pack.name.clone(),
        version: pack.version.clone(),
        description: pack.description.clone(),
        installed_version: Some(pack.version.clone()),
        settings: Vec::new(),
        revision: String::new(),
        kept,
        differs,
        causal_stats: Vec::new(),
        retired,
        blocked_by: Vec::new(),
        breaking: Vec::new(),
        locked: Vec::new(),
    })
}

/// Property keys a pack ships, by `type:<key>` and `link:<key>` (D368), and its clues, by
/// `clues:<type>`.
type Shipped = std::collections::BTreeMap<String, Vec<String>>;

/// What the last install of the pack shipped.
fn last_shipped(row: &packs::Model) -> Shipped {
    row.shipped_properties
        .clone()
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default()
}

/// The conversions of `pack` for `scope` (`type:<key>`, `link:<key>`) that concern this org
/// (D1437). A `move` or a `drop` of a property the pack no longer ships applies only to a
/// property its last install shipped: the org may have made its own of the same key since.
fn conversions_of(
    pack: &Pack,
    scope: &str,
    before: &Shipped,
    local: &[PropertyDef],
    shipped: &[PropertyDef],
) -> Vec<Conversion> {
    let has = |props: &[PropertyDef], key: &str| props.iter().any(|p| p.key == key);
    let all = pack.conversions.get(scope).into_iter().flatten();
    all.filter(|c| {
        has(shipped, &c.property)
            || (has(local, &c.property)
                && before.get(scope).is_some_and(|b| b.contains(&c.property)))
    })
    .cloned()
    .collect()
}

/// Takes out of `props` the properties `conversions` empty and the pack no longer ships.
fn drop_converted(
    conversions: &[Conversion],
    shipped: &[PropertyDef],
    props: &mut Vec<PropertyDef>,
) {
    props.retain(|p| {
        shipped.iter().any(|s| s.key == p.key)
            || !conversions.iter().any(|c| {
                c.property == p.key && matches!(c.op, ConversionOp::Move | ConversionOp::Drop)
            })
    });
}

/// The definition an install writes for the type `t`: the pack's, with what the org added
/// and the org's display layer.
#[allow(clippy::too_many_arguments)]
async fn upgraded_type(
    db: &DatabaseConnection,
    org_id: i64,
    s: &super::OrgSchema,
    before: &Shipped,
    display: &Value,
    pack: &Pack,
    t: &ObjectTypeDef,
    retired: &mut Vec<String>,
) -> Result<ObjectTypeDef> {
    let scope = format!("type:{}", t.key);
    let mut def = match s.object_type(&t.key) {
        Some(local) => {
            let mut def = keep_org_additions(t, local);
            let conv = conversions_of(pack, &scope, before, &local.properties, &t.properties);
            drop_converted(&conv, &t.properties, &mut def.properties);
            def
        }
        None => t.clone(),
    };
    let shipped: Vec<&str> = t.properties.iter().map(|p| p.key.as_str()).collect();
    let props = &mut def.properties;
    retire(db, org_id, before, &scope, &shipped, props, retired).await?;
    // A clue the pack no longer ships goes, and one on a property that is gone.
    let old = before.get(&format!("clues:{}", t.key));
    def.clues.retain(|c| {
        let dropped = old.is_some_and(|o| o.contains(&serde_json::json!(c).to_string()));
        (t.clues.contains(c) || !dropped)
            && (c.on != pnex_core::ontology::clue::ClueOn::Property
                || def.properties.iter().any(|p| p.key == c.key))
    });
    apply_display(display, &scope, &mut def.properties);
    apply_meaning(
        display.get(&scope),
        &mut def.description,
        &mut def.descriptions,
    );
    apply_look(display.get(&scope), &mut def);
    Ok(def)
}

/// [`upgraded_type`] for a link type the org holds.
#[allow(clippy::too_many_arguments)]
async fn upgraded_link(
    db: &DatabaseConnection,
    org_id: i64,
    before: &Shipped,
    display: &Value,
    pack: &Pack,
    l: &LinkTypeDef,
    local: &LinkTypeDef,
    retired: &mut Vec<String>,
) -> Result<LinkTypeDef> {
    let scope = format!("link:{}", l.key);
    let mut def = keep_org_link_additions(l, local);
    let conv = conversions_of(pack, &scope, before, &local.attributes, &l.attributes);
    drop_converted(&conv, &l.attributes, &mut def.attributes);
    let shipped: Vec<&str> = l.attributes.iter().map(|p| p.key.as_str()).collect();
    let attrs = &mut def.attributes;
    retire(db, org_id, before, &scope, &shipped, attrs, retired).await?;
    apply_display(display, &scope, &mut def.attributes);
    apply_meaning(
        display.get(&scope),
        &mut def.description,
        &mut def.descriptions,
    );
    Ok(def)
}

/// An extended type as an install writes it, with the conversions of its properties.
async fn upgraded_extension(
    db: &DatabaseConnection,
    org_id: i64,
    s: &super::OrgSchema,
    display: &Value,
    pack: &Pack,
    i: usize,
    retired: &mut Vec<String>,
) -> Result<(Vec<PropertyDef>, Vec<Conversion>)> {
    let e = &pack.extends[i];
    let mut props = extended_properties(s, pack, i)?;
    let Some(target) = s.object_type(&e.type_key) else {
        return Err(invalid(format!("extends.{i}.type"), FIELD_INVALID));
    };
    // What the extension no longer ships leaves the type unless an object holds
    // a value for it. A kept one stays the pack's: a later version shipping it
    // again replaces it instead of colliding.
    let scope = format!("type:{}", e.type_key);
    let gone: Vec<PropertyDef> = target
        .properties
        .iter()
        .filter(|p| p.pack.as_deref() == Some(pack.key.as_str()))
        .filter(|p| !e.properties.iter().any(|q| q.key == p.key))
        .cloned()
        .collect();
    let before: Shipped = [(scope.clone(), gone.iter().map(|p| p.key.clone()).collect())].into();
    let conv = conversions_of(pack, &scope, &before, &target.properties, &e.properties);
    props.extend(gone);
    // The rest of the type stays: only what this pack added may leave it.
    drop_converted(&conv, &e.properties, &mut props);
    let shipped: Vec<&str> = e.properties.iter().map(|p| p.key.as_str()).collect();
    retire(db, org_id, &before, &scope, &shipped, &mut props, retired).await?;
    apply_display(display, &scope, &mut props);
    Ok((props, conv))
}

/// Before the import of `pack` asked by `performer`: the definitions it writes keep every
/// step reserved to a performer, unless a person asks (D1411, SEC-132).
pub async fn check_performers(
    db: &DatabaseConnection,
    org_id: i64,
    performer: Option<pnex_core::ontology::schema::Performer>,
    pack: &Pack,
) -> Result<()> {
    let s = schema(db, org_id).await?;
    let before = packs::Entity::find()
        .filter(packs::Column::OrgId.eq(org_id))
        .filter(packs::Column::Key.eq(pack.key.as_str()))
        .one(db)
        .await?
        .as_ref()
        .map(last_shipped)
        .unwrap_or_default();
    let display = display_layer(db, org_id, &pack.key).await?;
    let mut ignored = Vec::new();
    for t in &pack.types {
        let def = upgraded_type(db, org_id, &s, &before, &display, pack, t, &mut ignored).await?;
        types::check_performers(db, org_id, performer, &def).await?;
    }
    for (i, e) in pack.extends.iter().enumerate() {
        let Some(local) = s.object_type(&e.type_key) else {
            continue;
        };
        let (properties, _) =
            upgraded_extension(db, org_id, &s, &display, pack, i, &mut ignored).await?;
        let def = ObjectTypeDef {
            properties,
            ..local.clone()
        };
        types::check_performers(db, org_id, performer, &def).await?;
    }
    Ok(())
}

/// What a version of a pack does to the types the org holds.
struct Upgrade {
    /// Properties (`<type>.<key>`) whose stored values it would make wrong, its own
    /// conversions applied (D1437).
    breaking: Vec<Breaking>,
    /// Each type of the org it writes: before, after, and are values converted?
    types: Vec<(ObjectTypeDef, ObjectTypeDef, bool)>,
}

impl Upgrade {
    /// The locked types it would break (D1510).
    async fn locked(&self, db: &DatabaseConnection, org_id: i64) -> Result<Vec<LockedType>> {
        let mut locks = super::type_plan::locks(db, org_id).await?;
        locks.retain(|key, _| self.types.iter().any(|(old, _, _)| old.key == *key));
        if locks.is_empty() {
            return Ok(Vec::new());
        }
        let documents = super::type_plan::Documents::load(db, org_id).await?;
        let broken = self.types.iter().filter(|(old, new, values)| {
            locks.contains_key(&old.key) && (*values || documents.breaks(old, new))
        });
        Ok(broken
            .filter_map(|(old, _, _)| {
                Some(LockedType {
                    type_key: old.key.clone(),
                    reason: locks.get(&old.key)?.reason.clone(),
                })
            })
            .collect())
    }

    /// Does it convert values, or break something that names a type?
    async fn needs_person(&self, db: &DatabaseConnection, org_id: i64) -> Result<bool> {
        if self.types.iter().any(|(_, _, values)| *values) {
            return Ok(true);
        }
        let documents = super::type_plan::Documents::load(db, org_id).await?;
        Ok(self
            .types
            .iter()
            .any(|(old, new, _)| documents.breaks(old, new)))
    }
}

/// Before the install of `pack` asked by `performer`: only a person takes a version that
/// converts values or breaks a dependent (D1510). The packs it requires count too.
pub async fn check_person(
    db: &DatabaseConnection,
    org_id: i64,
    performer: Option<pnex_core::ontology::schema::Performer>,
    pack: &Pack,
) -> Result<()> {
    if performer == Some(pnex_core::ontology::schema::Performer::Human) {
        return Ok(());
    }
    for dep in shipped().iter().filter(|p| pack.requires.contains(&p.key)) {
        Box::pin(check_person(db, org_id, performer, dep)).await?;
    }
    let row = packs::Entity::find()
        .filter(packs::Column::OrgId.eq(org_id))
        .filter(packs::Column::Key.eq(pack.key.as_str()))
        .one(db)
        .await?;
    // A first install meets the types of the org through `extends` only.
    let before = row.as_ref().map(last_shipped).unwrap_or_default();
    if row.is_some_and(|r| in_place(&r, pack)) {
        return Ok(());
    }
    let s = schema(db, org_id).await?;
    let found = upgrade(db, org_id, &s, &before, pack).await?;
    match found.needs_person(db, org_id).await? {
        true => Err(OntologyError::TypePerson),
        false => Ok(()),
    }
}

/// Reads what installing `pack` over `before` does; writes nothing.
async fn upgrade(
    db: &DatabaseConnection,
    org_id: i64,
    s: &super::OrgSchema,
    before: &Shipped,
    pack: &Pack,
) -> Result<Upgrade> {
    let display = display_layer(db, org_id, &pack.key).await?;
    let mut out = Vec::new();
    let mut add = |key: &str, found: Vec<Breaking>| {
        out.extend(found.into_iter().map(|b| Breaking {
            property: format!("{key}.{}", b.property),
            ..b
        }));
    };
    let mut ignored = Vec::new();
    let mut types = Vec::new();
    // Refused without a conversion: the ones it ships convert values.
    let converts = async |old: &ObjectTypeDef, new: &ObjectTypeDef, conv: &[Conversion]| {
        if conv.is_empty() {
            return Ok::<_, OntologyError>(false);
        }
        Ok(!objects_of(db, org_id, old, new, &[], None)
            .await?
            .is_empty())
    };
    for t in &pack.types {
        let Some(local) = s.object_type(&t.key) else {
            continue;
        };
        let scope = format!("type:{}", t.key);
        let conv = conversions_of(pack, &scope, before, &local.properties, &t.properties);
        let def = upgraded_type(db, org_id, s, before, &display, pack, t, &mut ignored).await?;
        let found = objects_of(db, org_id, local, &def, &conv, None).await?;
        let values = !found.is_empty() || converts(local, &def, &conv).await?;
        add(&t.key, found);
        types.push((local.clone(), def, values));
    }
    for (i, e) in pack.extends.iter().enumerate() {
        let Some(local) = s.object_type(&e.type_key) else {
            continue;
        };
        let (properties, conv) =
            upgraded_extension(db, org_id, s, &display, pack, i, &mut ignored).await?;
        let def = ObjectTypeDef {
            properties,
            ..local.clone()
        };
        let found = objects_of(db, org_id, local, &def, &conv, None).await?;
        let values = !found.is_empty() || converts(local, &def, &conv).await?;
        add(&e.type_key, found);
        types.push((local.clone(), def, values));
    }
    for l in &pack.link_types {
        let Some(local) = s.link_type(&l.key) else {
            continue;
        };
        let scope = format!("link:{}", l.key);
        let conv = conversions_of(pack, &scope, before, &local.attributes, &l.attributes);
        let def = upgraded_link(db, org_id, before, &display, pack, l, local, &mut ignored).await?;
        add(
            &l.key,
            links_of(db, org_id, local, &def, &conv, None).await?,
        );
    }
    Ok(Upgrade {
        breaking: out,
        types,
    })
}

fn shipped_properties(pack: &Pack) -> Value {
    let keys = |props: &[PropertyDef]| props.iter().map(|p| p.key.clone()).collect::<Vec<_>>();
    let map: Shipped = pack
        .types
        .iter()
        .map(|t| (format!("type:{}", t.key), keys(&t.properties)))
        .chain(
            pack.link_types
                .iter()
                .map(|l| (format!("link:{}", l.key), keys(&l.attributes))),
        )
        .chain(
            pack.types
                .iter()
                .map(|t| (format!("clues:{}", t.key), clue_keys(&t.clues))),
        )
        .collect();
    serde_json::to_value(map).unwrap_or_default()
}

fn clue_keys(clues: &[pnex_core::ontology::clue::Clue]) -> Vec<String> {
    clues
        .iter()
        .map(|c| serde_json::json!(c).to_string())
        .collect()
}

/// A property the last install shipped and this one does not leaves `props`
/// when no object or link of the org, history included, holds a value for
/// it; otherwise it stays as the org's own and is named in `retired`
/// (`<scope key>.<property>`, Shan 2026-12-03).
#[allow(clippy::too_many_arguments)]
async fn retire(
    db: &DatabaseConnection,
    org_id: i64,
    before: &Shipped,
    scope: &str,
    shipped: &[&str],
    props: &mut Vec<PropertyDef>,
    retired: &mut Vec<String>,
) -> Result<()> {
    let Some(old) = before.get(scope) else {
        return Ok(());
    };
    let (sql, key) = match scope.split_once(':') {
        Some(("type", k)) => (
            "SELECT EXISTS (SELECT 1 FROM objects WHERE org_id = $1 AND type_key = $2 \
               AND properties -> $3 IS NOT NULL AND properties -> $3 <> 'null'::jsonb) AS used",
            k,
        ),
        Some(("link", k)) => (
            "SELECT EXISTS (SELECT 1 FROM resource_edges WHERE org_id = $1 AND relation = $2 \
               AND attributes -> $3 IS NOT NULL AND attributes -> $3 <> 'null'::jsonb) AS used",
            k,
        ),
        _ => return Ok(()),
    };
    for gone in old.iter().filter(|k| !shipped.contains(&k.as_str())) {
        if !props.iter().any(|p| &p.key == gone) {
            continue;
        }
        let used = db
            .query_one_raw(sea_orm::Statement::from_sql_and_values(
                sea_orm::DatabaseBackend::Postgres,
                sql,
                vec![org_id.into(), key.into(), gone.clone().into()],
            ))
            .await?
            .and_then(|r| r.try_get::<bool>("", "used").ok())
            .unwrap_or(true);
        if used {
            retired.push(format!("{key}.{gone}"));
        } else {
            props.retain(|p| &p.key != gone);
        }
    }
    Ok(())
}

/// Flows the pack wrote and no longer ships (web-presence.md D359: the
/// France Compétences ingestion flow) go at an upgrade, when the org never
/// edited nor deployed them; any other stays the org's.
async fn drop_unshipped_flows(db: &DatabaseConnection, org_id: i64, pack: &Pack) -> Result<()> {
    use crate::models::_entities::flows;
    let shipped: Vec<&str> = pack.flows.iter().map(|f| f.name.trim()).collect();
    let rows = db
        .query_all_raw(sea_orm::Statement::from_sql_and_values(
            sea_orm::DatabaseBackend::Postgres,
            "SELECT f.id FROM flows f WHERE f.org_id = $1 AND f.deployed_version_id IS NULL \
               AND NOT (f.name = ANY($2)) \
               AND EXISTS (SELECT 1 FROM flow_versions v WHERE v.flow_id = f.id) \
               AND NOT EXISTS (SELECT 1 FROM flow_versions v WHERE v.flow_id = f.id \
                               AND split_part(v.source_ref, '@', 1) <> $3)",
            vec![
                org_id.into(),
                shipped
                    .iter()
                    .map(|n| n.to_string())
                    .collect::<Vec<_>>()
                    .into(),
                format!("pack:{}", pack.key).into(),
            ],
        ))
        .await?;
    for id in rows.iter().filter_map(|r| r.try_get::<i64>("", "id").ok()) {
        crate::services::resources::purge_for(
            db,
            org_id,
            pnex_core::resources::KIND_FLOW,
            &id.to_string(),
        )
        .await?;
        crate::services::secrets::flow::release(db, org_id, id)
            .await
            .map_err(|e| OntologyError::Db(sea_orm::DbErr::Custom(e.to_string())))?;
        flows::Entity::delete_by_id(id).exec(db).await?;
        tracing::info!(org_id, flow_id = id, pack = %pack.key, "unshipped pack flow removed");
    }
    Ok(())
}

/// D306: adds the pack's optional properties to a system type or to a type
/// of a required pack. The properties this pack added before are replaced
/// (upgrade); one it no longer ships follows D368 (`retire`). A key the type
/// already has otherwise refuses the install.
async fn install_extensions(
    db: &DatabaseConnection,
    org_id: i64,
    pack: &Pack,
    retired: &mut Vec<String>,
) -> Result<()> {
    if pack.extends.is_empty() {
        return Ok(());
    }
    let s = schema(db, org_id).await?;
    let display = display_layer(db, org_id, &pack.key).await?;
    for (i, e) in pack.extends.iter().enumerate() {
        let (properties, conversions) =
            upgraded_extension(db, org_id, &s, &display, pack, i, retired).await?;
        let Some((target, version, _)) = s.types.iter().find(|(t, _, _)| t.key == e.type_key)
        else {
            return Err(invalid(format!("extends.{i}.type"), FIELD_INVALID));
        };
        types::update(
            db,
            org_id,
            &e.type_key,
            &pnex_core::provenance::Provenance::source(format!(
                "pack:{}@{}",
                pack.key, pack.version
            )),
            &ObjectTypeInput {
                def: ObjectTypeDef {
                    properties,
                    actions: extended_actions(&target.actions, &e.actions),
                    ..target.clone()
                },
                expected_version: Some(*version),
                conversions,
                plan: None,
            },
        )
        .await?;
    }
    Ok(())
}

/// The type's actions with the extension's: one of the same key is replaced.
/// shortcut: an action a later pack version drops stays on the type (actions
/// carry no owner); give `ActionDef` a `pack` field if one is ever removed.
fn extended_actions(
    own: &[pnex_core::ontology::ActionDef],
    added: &[pnex_core::ontology::ActionDef],
) -> Vec<pnex_core::ontology::ActionDef> {
    own.iter()
        .filter(|a| !added.iter().any(|b| b.key == a.key))
        .chain(added)
        .cloned()
        .collect()
}

/// Keys of the shipped packs `pack` builds on, directly or not.
pub fn requires_closure(pack: &Pack) -> Vec<String> {
    let all = shipped();
    let mut keys = pack.requires.clone();
    let mut i = 0;
    while i < keys.len() {
        if let Some(dep) = all.iter().find(|p| p.key == keys[i]) {
            for k in &dep.requires {
                if !keys.contains(k) {
                    keys.push(k.clone());
                }
            }
        }
        i += 1;
    }
    keys
}

/// Whether `owner` gives a key up to `taker` on upgrade: the shipped
/// `owner` now builds on `taker`, which took the key over (crm.md
/// D343: `companies_fr` handing its shared fields to `companies`).
fn hands_over(owner: &str, taker: &str) -> bool {
    shipped()
        .iter()
        .find(|p| p.key == owner)
        .is_some_and(|p| requires_closure(p).iter().any(|k| k == taker))
}

/// The properties of the type extended by `pack.extends[i]` once extended,
/// or the field error refusing the extension.
fn extended_properties(
    s: &super::OrgSchema,
    pack: &Pack,
    i: usize,
) -> Result<Vec<pnex_core::ontology::PropertyDef>> {
    let e = &pack.extends[i];
    let at = |f: &str| format!("extends.{i}.{f}");
    let Some((target, _, owner)) = s.types.iter().find(|(t, _, _)| t.key == e.type_key) else {
        return Err(invalid(at("type"), FIELD_INVALID));
    };
    let owned_by_dep = owner
        .as_ref()
        .is_some_and(|o| requires_closure(pack).contains(o));
    if !(target.system || owned_by_dep) {
        return Err(invalid(at("type"), FIELD_INVALID));
    }
    pnex_core::ontology::schema::check_defs(&e.properties, &at("properties"), &|k| s.knows(k))?;
    let mut props = target.properties.clone();
    props.retain(|p| match p.pack.as_deref() {
        Some(o) if o == pack.key => false,
        Some(o) => !(hands_over(o, &pack.key) && e.properties.iter().any(|q| q.key == p.key)),
        None => true,
    });
    for (j, p) in e.properties.iter().enumerate() {
        if p.required {
            return Err(invalid(
                at(&format!("properties.{j}.required")),
                FIELD_INVALID,
            ));
        }
        if props.iter().any(|q| q.key == p.key) {
            return Err(invalid(at(&format!("properties.{j}.key")), "duplicate"));
        }
        props.push(pnex_core::ontology::PropertyDef {
            pack: Some(pack.key.clone()),
            ..p.clone()
        });
    }
    Ok(props)
}

/// D316: the pack's functions and flow models, created when the org has
/// none of that name. On an upgrade, one the org never edited (its latest
/// version is still the pack's) takes the new pack version, as do those
/// named in `take`; one the org edited is left alone (see `edited`). Flows
/// are drafts:
/// deploying them stays a human act (D123), so an upgraded flow runs at its
/// next deploy.
async fn install_automation(
    db: &DatabaseConnection,
    org_id: i64,
    user_id: Option<i64>,
    pack: &Pack,
    take: &[String],
) -> Result<()> {
    use crate::models::_entities::{flows, functions};
    if pack.functions.is_empty() && pack.flows.is_empty() {
        return Ok(());
    }
    // name → (id, version, inputs, outputs) of the org's functions.
    let mut known: std::collections::HashMap<
        String,
        (i64, i64, serde_json::Value, serde_json::Value),
    > = std::collections::HashMap::new();
    for (i, f) in pack.functions.iter().enumerate() {
        let existing = functions::Entity::find()
            .filter(functions::Column::OrgId.eq(org_id))
            .filter(functions::Column::Name.eq(f.name.trim()))
            .one(db)
            .await?;
        let note = format!("pack {} {}", pack.key, pack.version);
        let (id, version) = match existing {
            Some(row) => {
                let v = crate::services::functions::latest_version(db, row.id).await?;
                let pristine = v.as_ref().is_some_and(|v| {
                    pack_function_differs(f, &v.code, &v.inputs, &v.outputs)
                        && (pack_wrote(v.note.as_deref(), &pack.key) || take.contains(&f.name))
                });
                if !pristine {
                    (row.id, v)
                } else {
                    let id = row.id;
                    let (_, saved) = crate::services::functions::save_new_version(
                        db,
                        row,
                        &pnex_core::provenance::Provenance::source(format!("pack:{}@{}", pack.key, pack.version)),
                        &pnex_core::SaveFunctionVersion {
                            expected_version_number: v.map_or(0, |v| v.version_number),
                            code: Some(f.code.clone()),
                            inputs: Some(f.inputs.clone()),
                            outputs: Some(f.outputs.clone()),
                            name: None,
                            description: None,
                            note: Some(note),
                        },
                    )
                    .await
                    .map_err(|e| {
                        tracing::warn!(pack = %pack.key, function = %f.name, error = %e, "pack function upgrade refused");
                        invalid(format!("functions.{i}"), FIELD_INVALID)
                    })?;
                    (id, saved)
                }
            }
            None => {
                let (row, v) = crate::services::functions::create_function(
                    db,
                    org_id,
                    &pnex_core::provenance::Provenance::source(format!("pack:{}@{}", pack.key, pack.version)),
                    &pnex_core::CreateFunction {
                        key: None,
                        name: f.name.clone(),
                        language: f.language,
                        description: Some(f.description.clone()).filter(|d| !d.is_empty()),
                        code: f.code.clone(),
                        inputs: f.inputs.clone(),
                        outputs: f.outputs.clone(),
                        note: Some(note),
                    },
                )
                .await
                .map_err(|e| {
                    tracing::warn!(pack = %pack.key, function = %f.name, error = %e, "pack function refused");
                    invalid(format!("functions.{i}"), FIELD_INVALID)
                })?;
                (row.id, Some(v))
            }
        };
        if let Some(v) = version {
            known.insert(f.name.clone(), (id, v.version_number, v.inputs, v.outputs));
        }
    }
    let prov =
        pnex_core::provenance::Provenance::source(format!("pack:{}@{}", pack.key, pack.version));
    let own = format!("pack:{}", pack.key);
    let writer = crate::services::secrets::flow::GraphWriter {
        ring: None,
        user_id,
        can_write_secrets: false,
    };
    for (i, f) in pack.flows.iter().enumerate() {
        let existing = flows::Entity::find()
            .filter(flows::Column::OrgId.eq(org_id))
            .filter(flows::Column::Name.eq(f.name.trim()))
            .one(db)
            .await?;
        let latest = match &existing {
            Some(row) => {
                crate::models::_entities::flow_versions::Entity::find()
                    .filter(crate::models::_entities::flow_versions::Column::FlowId.eq(row.id))
                    .order_by_desc(crate::models::_entities::flow_versions::Column::VersionNumber)
                    .one(db)
                    .await?
            }
            None => None,
        };
        // An existing flow is upgraded only while its latest version is
        // still the pack's own (a human save takes its author away).
        if existing.is_some()
            && !take.contains(&f.name)
            && !latest
                .as_ref()
                .is_some_and(|v| v.source_ref.split('@').next() == Some(own.as_str()))
        {
            continue;
        }
        let mut graph = f.graph.clone();
        resolve_functions(&mut graph, |name| {
            known
                .get(name)
                .map(|(id, v, inputs, outputs)| (*id, *v, inputs.clone(), outputs.clone()))
        });
        resolve_agents(db, org_id, &mut graph).await?;
        let graph: pnex_core::FlowGraph = serde_json::from_value(graph)
            .map_err(|_| invalid(format!("flows.{i}.graph"), FIELD_INVALID))?;
        let note = Some(f.note.clone()).filter(|n| !n.is_empty());
        let written = match (existing, latest) {
            (Some(row), Some(v)) => {
                if serde_json::to_value(&graph).ok().as_ref() == Some(&v.graph) {
                    continue;
                }
                crate::services::flow::append_version(
                    db,
                    &row,
                    v.version_number,
                    &graph,
                    None,
                    &prov,
                    note,
                    &writer,
                )
                .await
            }
            _ => {
                crate::services::flow::create_flow(
                    db, org_id, None, &f.name, &graph, None, &prov, note, &writer,
                )
                .await
            }
        };
        written.map_err(|e| {
            tracing::warn!(pack = %pack.key, flow = %f.name, error = ?e, "pack flow refused");
            invalid(format!("flows.{i}"), FIELD_INVALID)
        })?;
    }
    Ok(())
}

/// What the person installing a pack may do in the org.
async fn installer_grants(
    db: &DatabaseConnection,
    org_id: i64,
    user: i64,
) -> Result<crate::services::iam::Grants> {
    use crate::models::_entities::organization_members as m;
    let role = m::Entity::find()
        .filter(m::Column::OrgId.eq(org_id))
        .filter(m::Column::UserId.eq(user))
        .one(db)
        .await?
        .map(|r| r.role);
    Ok(crate::services::iam::store::grants(db, org_id, user, role.as_ref()).await?)
}

/// Creates the pack's connectors the org has none of by name, without a secret
/// (connectors.md D1232). It asks for the right the connector route asks for: an install
/// without it creates none, and the pack's queries say which connector is missing.
async fn install_connectors(
    db: &DatabaseConnection,
    org_id: i64,
    user_id: Option<i64>,
    pack: &Pack,
) -> Result<()> {
    let Some(user) = user_id.filter(|_| !pack.connectors.is_empty()) else {
        return Ok(());
    };
    if !installer_grants(db, org_id, user)
        .await?
        .can("connectors:write")
    {
        tracing::info!(pack = %pack.key, "pack connectors skipped: the installer cannot write connectors");
        return Ok(());
    }
    use crate::services::connectors::ConnectorError;
    for (i, c) in pack.connectors.iter().enumerate() {
        crate::services::connectors::create_shipped(db, org_id, user, c, &pack.key)
            .await
            .map_err(|e| match e {
                ConnectorError::Db(e) => OntologyError::Db(e),
                ConnectorError::Invalid { field, token } => {
                    invalid(format!("connectors.{i}.{field}"), token)
                }
                e => {
                    tracing::warn!(pack = %pack.key, connector = %c.name, error = ?e, "pack connector refused");
                    invalid(format!("connectors.{i}"), FIELD_INVALID)
                }
            })?;
    }
    Ok(())
}

/// Creates the pack's internal agents the org has none of by name (agents.md D1149).
/// They need a person allowed to manage agents: an install without one creates none,
/// and the flow model that runs them stays without an agent until someone adds it.
async fn install_agents(
    db: &DatabaseConnection,
    org_id: i64,
    user_id: Option<i64>,
    pack: &Pack,
) -> Result<()> {
    let Some(user) = user_id.filter(|_| !pack.agents.is_empty()) else {
        return Ok(());
    };
    let grants = installer_grants(db, org_id, user).await?;
    if !grants.can("agents:write") {
        tracing::info!(pack = %pack.key, "pack agents skipped: the installer cannot manage agents");
        return Ok(());
    }
    for (i, a) in pack.agents.iter().enumerate() {
        let body = pnex_core::agents::AgentCreate {
            name: a.name.clone(),
            description: a.description.clone(),
            role: a.role,
            spec: pnex_core::agents::AgentSpec {
                level: pnex_core::agents::AgentLevel::Internal,
                timeout_secs: 600,
                inputs: a.inputs.clone(),
                tools: a.tools.clone(),
                max_steps: a.max_steps,
                ..Default::default()
            },
        };
        match crate::services::agents::create(db, org_id, user, &grants, &body).await {
            Ok(_) | Err(crate::services::agents::AgentError::NameTaken) => {}
            Err(crate::services::agents::AgentError::Quota { max }) => {
                tracing::info!(pack = %pack.key, agent = %a.name, max, "pack agent skipped: agent quota reached");
            }
            Err(e) => {
                tracing::warn!(pack = %pack.key, agent = %a.name, error = ?e, "pack agent refused");
                return Err(invalid(format!("agents.{i}"), FIELD_INVALID));
            }
        }
    }
    Ok(())
}

/// Creates or proposes the pack's prompts and skills (ai-instructions.md D1176): drafts
/// only, so they need no right beyond the install; a person activates them.
async fn install_instructions(
    db: &DatabaseConnection,
    org_id: i64,
    user_id: Option<i64>,
    pack: &Pack,
) -> Result<()> {
    use crate::services::ai_instructions::{install_shipped, InstructionError};
    let source = format!("pack:{}@{}", pack.key, pack.version);
    for (i, n) in pack.instructions.iter().enumerate() {
        install_shipped(db, org_id, user_id, &source, n)
            .await
            .map_err(|e| match e {
                InstructionError::Db(e) => OntologyError::Db(e),
                InstructionError::Proposal(e) => e,
                InstructionError::Invalid { field, token } => {
                    invalid(format!("instructions.{i}.{field}"), token)
                }
                e => {
                    tracing::warn!(pack = %pack.key, instruction = %n.name, error = ?e, "pack instruction refused");
                    invalid(format!("instructions.{i}"), FIELD_INVALID)
                }
            })?;
    }
    Ok(())
}

/// `agent_run` nodes naming an agent (`agent_name`, no id) get the id of the
/// org's agent of that name, when there is one.
async fn resolve_agents(
    db: &DatabaseConnection,
    org_id: i64,
    graph: &mut serde_json::Value,
) -> Result<()> {
    let Some(nodes) = graph.get_mut("nodes").and_then(|n| n.as_array_mut()) else {
        return Ok(());
    };
    for n in nodes.iter_mut().filter(|n| n["kind"] == "agent_run") {
        let Some(name) = n["config"]
            .as_object_mut()
            .and_then(|c| c.remove("agent_name"))
        else {
            continue;
        };
        let row = db
            .query_one_raw(sea_orm::Statement::from_sql_and_values(
                sea_orm::DatabaseBackend::Postgres,
                "SELECT id::text AS id FROM agents WHERE org_id = $1 AND lower(name) = lower($2)",
                vec![org_id.into(), name.as_str().unwrap_or_default().into()],
            ))
            .await?;
        if let Some(r) = row {
            n["config"]["agent_id"] = r.try_get::<String>("", "id")?.into();
        }
    }
    Ok(())
}

/// Whether a version note was written by `key`'s install (`pack <key> <v>`).
fn pack_wrote(note: Option<&str>, key: &str) -> bool {
    note.and_then(|n| n.strip_prefix("pack "))
        .and_then(|n| n.strip_prefix(key))
        .is_some_and(|rest| rest.starts_with(' '))
}

/// Function nodes naming a function (`function_name`, no id) get the id,
/// version and declared rows of the org's function of that name.
pub fn resolve_functions(
    graph: &mut serde_json::Value,
    lookup: impl Fn(&str) -> Option<(i64, i64, serde_json::Value, serde_json::Value)>,
) {
    let Some(nodes) = graph.get_mut("nodes").and_then(|n| n.as_array_mut()) else {
        return;
    };
    for n in nodes {
        if n["kind"] != "pnex_function" {
            continue;
        }
        let name = n["config"]["function_name"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        if let Some((id, v, inputs, outputs)) = lookup(&name) {
            let c = &mut n["config"];
            c["function_id"] = id.into();
            c["version_number"] = v.into();
            c["inputs"] = inputs;
            c["outputs"] = outputs;
        }
    }
}

async fn install_link(
    db: &DatabaseConnection,
    org_id: i64,
    s: &super::OrgSchema,
    pack: &Pack,
    l: &LinkTypeDef,
    before: &Shipped,
    retired: &mut Vec<String>,
) -> Result<()> {
    let pack_key = pack.key.as_str();
    match s.links.iter().find(|(d, _, _)| d.key == l.key) {
        None => {
            link_types::create(db, org_id, l, Some(pack_key)).await?;
        }
        Some((local, v, Some(pk))) if pk == pack_key || hands_over(pk, pack_key) => {
            let display = display_layer(db, org_id, pack_key).await?;
            let def = upgraded_link(db, org_id, before, &display, pack, l, local, retired).await?;
            let scope = format!("link:{}", l.key);
            link_types::update(
                db,
                org_id,
                &l.key,
                &format!("pack:{}@{}", pack.key, pack.version),
                &LinkTypeInput {
                    def,
                    expected_version: Some(*v),
                    conversions: conversions_of(
                        pack,
                        &scope,
                        before,
                        &local.attributes,
                        &l.attributes,
                    ),
                },
            )
            .await?;
            if pk != pack_key {
                link_types::set_pack(db, org_id, &l.key, pack_key).await?;
            }
        }
        Some(_) => return Err(OntologyError::KeyTaken),
    }
    Ok(())
}

/// The pack definition plus the properties and actions the org added
/// locally (keys the pack does not declare).
fn keep_org_additions(pack: &ObjectTypeDef, local: &ObjectTypeDef) -> ObjectTypeDef {
    let mut def = pack.clone();
    def.properties.extend(
        local
            .properties
            .iter()
            .filter(|p| !pack.properties.iter().any(|q| q.key == p.key))
            .cloned(),
    );
    def.actions.extend(
        local
            .actions
            .iter()
            .filter(|a| !pack.actions.iter().any(|b| b.key == a.key))
            .cloned(),
    );
    def.clues.extend(
        local
            .clues
            .iter()
            .filter(|c| !pack.clues.contains(c))
            .cloned(),
    );
    def
}

/// The pack link type plus the attributes and source/target types the org
/// added locally.
fn keep_org_link_additions(pack: &LinkTypeDef, local: &LinkTypeDef) -> LinkTypeDef {
    let mut def = pack.clone();
    def.attributes.extend(
        local
            .attributes
            .iter()
            .filter(|a| !pack.attributes.iter().any(|b| b.key == a.key))
            .cloned(),
    );
    def.from_types = union(&pack.from_types, &local.from_types);
    def.to_types = union(&pack.to_types, &local.to_types);
    def
}

fn union(pack: &TypeSet, local: &TypeSet) -> TypeSet {
    match (pack, local) {
        (TypeSet::Only(p), TypeSet::Only(l)) => {
            let mut keys = p.clone();
            keys.extend(l.iter().filter(|k| !p.contains(k)).cloned());
            TypeSet::Only(keys)
        }
        _ => TypeSet::Any,
    }
}

/// The org's own schema as a pack (types and link types, system ones and
/// system extensions excluded).
pub async fn export(db: &DatabaseConnection, org_id: i64) -> Result<String> {
    let s = schema(db, org_id).await?;
    let types = s.org_types();
    // The interfaces its types implement go with them (D1443), so the export reads back.
    let interfaces = installed(db, org_id)
        .await?
        .into_iter()
        .flat_map(|p| p.interfaces)
        .filter(|i| types.iter().any(|t| t.implements.contains_key(&i.key)))
        .fold(
            Vec::new(),
            |mut all: Vec<pnex_core::ontology::interface::InterfaceDef>, i| {
                if !all.iter().any(|a| a.key == i.key) {
                    all.push(i);
                }
                all
            },
        );
    // A path names links declared before it (D1451).
    let mut link_types = s.org_links();
    link_types.sort_by_key(|l| !l.path.is_empty());
    let pack = Pack {
        apps: Vec::new(),
        descriptions: Default::default(),
        names: Default::default(),
        key: "org".into(),
        name: "Organization schema".into(),
        version: chrono::Utc::now().format("%Y%m%d%H%M%S").to_string(),
        requires: Vec::new(),
        description: String::new(),
        history: false,
        constraints: Vec::new(),
        interfaces,
        types,
        link_types,
        page_templates: Vec::new(),
        extends: Vec::new(),
        hierarchies: Vec::new(),
        imports: Vec::new(),
        functions: Vec::new(),
        pipeline_functions: Vec::new(),
        extractors: Vec::new(),
        connectors: Vec::new(),
        queries: Vec::new(),
        flows: Vec::new(),
        agents: Vec::new(),
        instructions: Vec::new(),
        settings: Vec::new(),
        causal_pairs: Vec::new(),
        conversions: Default::default(),
    };
    serde_saphyr::to_string(&pack)
        .map_err(|e| OntologyError::Db(sea_orm::DbErr::Custom(e.to_string())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_upgrade_keeps_the_icon_and_colour_the_org_chose() {
        let pack: ObjectTypeDef = serde_json::from_value(
            serde_json::json!({ "key": "t", "icon": "tag", "color": "cat-1" }),
        )
        .unwrap();
        let org = ObjectTypeDef {
            icon: "flag".into(),
            color: None,
            ..pack.clone()
        };
        let entry = Value::Object(look_diff(&org, &pack));
        assert_eq!(entry, serde_json::json!({ "icon": "flag", "color": null }));
        assert!(look_diff(&pack, &pack).is_empty());
        let mut next = ObjectTypeDef {
            color: Some("cat-2".into()),
            ..pack.clone()
        };
        apply_look(Some(&entry), &mut next);
        assert_eq!((next.icon.as_str(), next.color.as_deref()), ("flag", None));
        // A colour that is no token any more is dropped, never drawn.
        apply_look(Some(&serde_json::json!({ "color": "red" })), &mut next);
        assert_eq!(next.color, None);
    }

    #[test]
    fn the_revision_watch_asks_a_person_only_when_no_ai_mail_was_changed() {
        let crm = shipped().into_iter().find(|p| p.key == "crm").unwrap();
        let f = crm
            .functions
            .iter()
            .find(|f| f.name == "crm_revision_watch")
            .unwrap();
        let run = |rows: serde_json::Value| {
            let msg = serde_json::json!({"payload": rows, "today": "2026-12-14"});
            pnex_core::starlark_sandbox::execute(&f.code, &Default::default(), &msg, 1000)
                .unwrap()
                .return_json
        };
        let mail = |draft: &str, content: &str| serde_json::json!({"properties": {"draft": draft, "content": content}});
        assert_eq!(run(serde_json::json!([])), None);
        assert_eq!(
            run(serde_json::json!([mail("Thanks.", "Thanks, Anne.")])),
            None
        );
        let out = run(serde_json::json!([
            mail("Thanks.", "Thanks. "),
            mail("Hi", "")
        ]))
        .unwrap();
        assert_eq!(out["payload"]["ref"], "revision-watch:2026-12-14");
        assert!(out["payload"]["content"].as_str().unwrap().ends_with(
            "(1 sent). Read a few: either the skill writes well, or nobody reads the drafts."
        ));
    }

    #[test]
    fn an_org_removal_of_a_pack_colour_survives_the_upgrade() {
        let def = |v: Value| -> PropertyDef { serde_json::from_value(v).unwrap() };
        let pack = def(
            serde_json::json!({"key": "state", "kind": "enum", "values": ["ok", "ko"],
            "colors": {"ok": "green", "ko": "red"}, "labels": {"ok": {"fr": "Bon"}}}),
        );
        let org = def(
            serde_json::json!({"key": "state", "kind": "enum", "values": ["ok", "ko"],
            "colors": {"ko": "amber"}}),
        );
        let d = display_diff(&org, &pack).unwrap();
        let layer = serde_json::json!({ "type:t/state": d });
        let mut props = vec![pack];
        apply_display(&layer, "type:t", &mut props);
        assert_eq!(props[0].colors, org.colors);
        assert!(props[0].labels.is_empty());
    }

    #[test]
    fn a_description_the_org_wrote_survives_the_upgrade() {
        let def = |text: &str, fr: &str| -> PropertyDef {
            serde_json::from_value(serde_json::json!({"key": "amount", "kind": "number",
                "description": text, "descriptions": {"fr": fr}}))
            .unwrap()
        };
        let pack = def("Without tax.", "Hors taxes.");
        let org = def("Tax included, in our books.", "Taxes comprises, chez nous.");
        let layer = serde_json::json!({ "type:t/amount": display_diff(&org, &pack).unwrap() });
        let mut props = vec![def("Without tax, new wording.", "Hors taxes, reformulé.")];
        apply_display(&layer, "type:t", &mut props);
        assert_eq!(props[0], org);
        // A type saved before its pack described it is no override.
        let blank: PropertyDef =
            serde_json::from_value(serde_json::json!({"key": "amount", "kind": "number"})).unwrap();
        assert_eq!(display_diff(&blank, &pack), None);
    }

    #[test]
    fn a_property_takes_the_rules_of_the_constraint_it_cites() {
        let crm = shipped().into_iter().find(|p| p.key == "crm").unwrap();
        let source = |t: &str| {
            let ty = crm.types.iter().find(|x| x.key == t).unwrap();
            ty.properties
                .iter()
                .find(|p| p.key == "source")
                .unwrap()
                .clone()
        };
        let (lead, opp) = (source("lead"), source("opportunity"));
        assert_eq!(lead.kind, crm.constraints[0].kind);
        assert_eq!((&lead.kind, &lead.labels), (&opp.kind, &opp.labels));
        assert_eq!(lead.labels.len(), 7);
        let yaml = "key: t\nname: T\nversion: '1'\ntypes:\n  - key: t_a\n    name: A\n    \
                    properties:\n      - { key: s, name: S, constraint: nowhere }\n";
        assert!(parse(yaml).is_err());
        let ok = yaml
            .replace("nowhere", "source")
            .replace("version: '1'", "version: '1'\nrequires: [crm]");
        let t = &parse(&ok).unwrap().types[0].properties[0];
        assert_eq!(t.kind, lead.kind, "a required pack lends its constraints");
    }

    #[test]
    fn shipped_packs_are_valid() {
        let all = shipped();
        for p in &all {
            for q in &p.queries {
                let v = q.violations();
                assert!(v.is_empty(), "{}/{}: {v:?}", p.key, q.key);
                // A connector comes from the pack or from one it requires (D1236).
                let shipped_here = all
                    .iter()
                    .filter(|o| o.key == p.key || p.requires.contains(&o.key))
                    .flat_map(|o| &o.connectors)
                    .any(|c| c.name == q.connector);
                assert!(
                    q.connector.is_empty() || shipped_here,
                    "{}/{}: no connector {}",
                    p.key,
                    q.key,
                    q.connector
                );
            }
            for c in &p.connectors {
                let v = pnex_core::connectors::ConnectorInput::from(c.clone()).violation();
                assert!(v.is_none(), "{}/{}: {v:?}", p.key, c.name);
            }
            for e in &p.extractors {
                let v = e.violations();
                assert!(v.is_empty(), "{}/{}: {v:?}", p.key, e.key);
            }
        }
        // An object says what it is to whoever reads it, an AI first (D1220).
        for p in &all {
            for t in &p.types {
                assert!(
                    !t.description.is_empty() && t.descriptions.contains_key("fr"),
                    "{}/{}: no description",
                    p.key,
                    t.key
                );
            }
        }
        // A clue reads a link type of the pack, of one it requires, or of the system (D1405).
        for p in &all {
            for c in p.types.iter().flat_map(|t| &t.clues) {
                let Some(l) = c.link_type() else { continue };
                let known = all
                    .iter()
                    .filter(|o| o.key == p.key || p.requires.contains(&o.key))
                    .flat_map(|o| &o.link_types)
                    .any(|d| {
                        d.key == l
                            && c.only
                                .keys()
                                .all(|k| d.attributes.iter().any(|a| &a.key == k))
                    });
                assert!(known, "{}: clue on {l}", p.key);
            }
        }
        // A key belongs to one pack: two packs defining it cannot both install.
        let mut owner = std::collections::HashMap::new();
        for p in &all {
            let keys = p.types.iter().map(|t| &t.key);
            for k in keys.chain(p.link_types.iter().map(|l| &l.key)) {
                if let Some(other) = owner.insert(k.clone(), &p.key) {
                    panic!("{k}: defined by {other} and {}", p.key);
                }
            }
        }
        for p in &all {
            // A pack sees its own types and those of the packs it requires,
            // directly or not.
            let mut keys = p.requires.clone();
            let mut i = 0;
            while i < keys.len() {
                let dep = all.iter().find(|d| d.key == keys[i]);
                let dep = dep.unwrap_or_else(|| panic!("{}: unknown required pack", p.key));
                keys.extend(
                    dep.requires
                        .iter()
                        .filter(|k| !keys.contains(k))
                        .cloned()
                        .collect::<Vec<_>>(),
                );
                i += 1;
            }
            let deps: Vec<&Pack> = all.iter().filter(|d| keys.contains(&d.key)).collect();
            let known = |k: &str| {
                pnex_core::ontology::system_object_types()
                    .iter()
                    .any(|t| t.key == k)
                    || p.types.iter().any(|t| t.key == k)
                    || deps.iter().any(|d| d.types.iter().any(|t| t.key == k))
                    || p.interfaces
                        .iter()
                        .chain(deps.iter().flat_map(|d| d.interfaces.iter()))
                        .any(|i| i.key == k)
            };
            for t in &p.types {
                t.check(&known)
                    .unwrap_or_else(|e| panic!("{}: {e:?}", t.key));
            }
            for l in &p.link_types {
                l.check(&known)
                    .unwrap_or_else(|e| panic!("{}: {e:?}", l.key));
            }
            for e in &p.extends {
                let in_dep = deps
                    .iter()
                    .any(|d| d.types.iter().any(|t| t.key == e.type_key));
                let system = pnex_core::ontology::system_object_types()
                    .iter()
                    .any(|t| t.key == e.type_key);
                assert!(in_dep || system, "{}: extends {}", p.key, e.type_key);
                pnex_core::ontology::schema::check_defs(&e.properties, "extends", &known)
                    .unwrap_or_else(|err| panic!("{}: {err:?}", e.type_key));
                assert!(e.properties.iter().all(|q| !q.required));
            }
            let links: Vec<&str> = deps
                .iter()
                .flat_map(|d| d.link_types.iter())
                .chain(p.link_types.iter())
                .map(|l| l.key.as_str())
                .collect();
            for h in &p.hierarchies {
                for s in &h.steps {
                    assert!(links.contains(&s.link.as_str()), "{}: {}", h.key, s.link);
                }
            }
            // Every template speaks English and French with the same
            // placeholders (D370): a translation never drops a field.
            for t in &p.page_templates {
                let marks = |b: &str| -> std::collections::BTreeSet<String> {
                    b.match_indices("{{")
                        .filter_map(|(i, _)| b[i..].find("}}").map(|j| b[i..i + j + 2].to_string()))
                        .collect()
                };
                let fr = t
                    .bodies
                    .get("fr")
                    .unwrap_or_else(|| panic!("{}: {} has no French body", p.key, t.key));
                assert_eq!(
                    marks(&t.body),
                    marks(fr),
                    "{}: {} placeholders differ",
                    p.key,
                    t.key
                );
            }
            // A template filled from an object links back to it (D340).
            for t in &p.page_templates {
                if let Some(l) = &t.link {
                    let subject = t
                        .subject
                        .as_deref()
                        .expect("a linked template has a subject");
                    let def = deps
                        .iter()
                        .flat_map(|d| d.link_types.iter())
                        .chain(p.link_types.iter())
                        .find(|d| &d.key == l)
                        .unwrap_or_else(|| panic!("{}: template {} link {l}", p.key, t.key));
                    assert!(
                        def.allows(l, "doc", subject, &|_, _| false),
                        "{}: {l} doc → {subject}",
                        p.key
                    );
                }
            }
            // Shipped mappings fit the schema the pack installs: system,
            // required and own types, extended by the whole chain.
            let chain: Vec<&Pack> = deps.iter().copied().chain([p]).collect();
            let mut types: Vec<ObjectTypeDef> = pnex_core::ontology::system_object_types();
            types.extend(chain.iter().flat_map(|d| d.types.iter().cloned()));
            for e in chain.iter().flat_map(|d| d.extends.iter()) {
                if let Some(t) = types.iter_mut().find(|t| t.key == e.type_key) {
                    t.properties.extend(e.properties.iter().cloned());
                }
            }
            let mut link_defs = pnex_core::ontology::system_link_types();
            link_defs.extend(chain.iter().flat_map(|d| d.link_types.iter().cloned()));
            // Flow models are valid once their functions are resolved, and
            // every function of the pack declares a valid interface.
            for f in &p.functions {
                pnex_core::FunctionSignature {
                    inputs: f.inputs.clone(),
                    outputs: f.outputs.clone(),
                }
                .validate()
                .unwrap_or_else(|e| panic!("{}: function {}: {e:?}", p.key, f.name));
            }
            for f in &p.flows {
                let mut g = f.graph.clone();
                resolve_functions(&mut g, |name| {
                    p.functions.iter().find(|x| x.name == name).map(|x| {
                        (
                            1,
                            1,
                            serde_json::to_value(&x.inputs).unwrap(),
                            serde_json::to_value(&x.outputs).unwrap(),
                        )
                    })
                });
                let g: pnex_core::FlowGraph = serde_json::from_value(g)
                    .unwrap_or_else(|e| panic!("{}: flow {}: {e}", p.key, f.name));
                let v = pnex_core::validate_graph(&g);
                assert!(v.is_empty(), "{}: flow {}: {v:?}", p.key, f.name);
            }
            for i in &p.imports {
                // An import of detection rules writes no object: its pipeline is checked by
                // `every_pack_import_makes_a_valid_org_pipeline`.
                let copy = super::super::imports::pack_copy(p, i);
                if i.mapping.objects.is_empty() && copy.is_some_and(|d| d.writes_detections()) {
                    continue;
                }
                pnex_core::ontology::import::check(
                    &i.mapping,
                    &pnex_core::ontology::import::Schema {
                        types: &types,
                        links: &link_defs,
                    },
                )
                .unwrap_or_else(|e| panic!("{}: import {}: {e:?}", p.key, i.name));
            }
        }
    }

    #[test]
    fn only_the_packs_own_note_counts_as_unedited() {
        assert!(super::pack_wrote(
            Some("pack web_presence 1.2.0"),
            "web_presence"
        ));
        assert!(!super::pack_wrote(
            Some("pack web_presencex 1.0.0"),
            "web_presence"
        ));
        assert!(!super::pack_wrote(Some("my fix"), "web_presence"));
        assert!(!super::pack_wrote(None, "web_presence"));
    }

    #[test]
    fn export_round_trips_through_parse() {
        let p = shipped().remove(0);
        let yaml = serde_saphyr::to_string(&p).unwrap();
        assert_eq!(parse(&yaml).unwrap(), p);
    }
}
