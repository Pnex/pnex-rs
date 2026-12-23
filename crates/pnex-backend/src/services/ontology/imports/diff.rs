//! The difference of a run (D301): every record planned by the mapping,
//! objects deduplicated on their natural key (D302) and matched in
//! batches, links matched on their open pair, and in snapshot mode what
//! this import wrote before and the run no longer holds.

use std::collections::{BTreeMap, HashMap, HashSet};

use pnex_core::err_codes::FIELD_REQUIRED;
use pnex_core::ontology::import::{
    plan_row, DiffClose, DiffCreate, DiffEnd, DiffLink, DiffLinkUpdate, DiffUpdate, ImportDiff,
    Mapping, RowIssue, Schema, ValueChange, FIELD_OPPOSED_CONTACT, FIELD_UNKNOWN_KEY,
};
use pnex_core::ontology::schema::check_values;
use sea_orm::{ConnectionTrait, DatabaseBackend, FromQueryResult, Statement};
use serde_json::{Map, Value};
use uuid::Uuid;

use super::super::{OntologyError, OrgSchema, Result};

/// Keys looked up per query.
const BATCH: usize = 1_000;

#[derive(Debug, FromQueryResult)]
struct Live {
    id: Uuid,
    title: String,
    version: i32,
    properties: Value,
    k: String,
}

#[derive(Debug, Clone, FromQueryResult)]
struct Edge {
    id: i64,
    relation: String,
    source_object_id: Uuid,
    target_object_id: Uuid,
    attributes: Value,
}

/// An object of the run, deduplicated on (type, key).
struct Agg {
    row: usize,
    entry: usize,
    type_key: String,
    key_prop: String,
    key: String,
    title: String,
    titled: bool,
    properties: Map<String, Value>,
    defaults: Map<String, Value>,
    location: Option<(f64, f64)>,
    create: bool,
    update: bool,
    missing: pnex_core::ontology::import::Missing,
    /// Objects it needs (indexes in the run's objects): written only when
    /// one of them resolves.
    needs: Vec<usize>,
    /// Set by [`Planned::delta`]: an existing object gets only what changed in
    /// the source. A creation still takes the whole document.
    changed: Option<Map<String, Value>>,
    /// The source changed the title (always, without a delta).
    title_changed: bool,
    /// Set by [`Planned::delta`]: nothing to write. Absent from the ontology, a
    /// person took it out, and it stays out.
    unchanged: bool,
    /// Set by [`Planned::delta`]: what the last run wrote for the changed `person_wins`
    /// properties (D1452). A value a person changed since is proposed, not written.
    base: Map<String, Value>,
}

/// How a run names an object it planned, in `object_import_runs.skipped_keys`.
fn skipped_key(type_key: &str, key: &str) -> String {
    format!("{type_key}\u{1f}{key}")
}

enum End {
    Existing(Uuid, String),
    Created(usize, String),
    Missing,
    /// Carries a contact point that objected or was erased (crm.md D610): left
    /// out for good, never retried.
    Opposed,
}

/// The source column that holds an object's key, as a row issue names it.
fn key_column(m: &Mapping, a: &Agg) -> String {
    m.objects[a.entry].properties[&a.key_prop]
        .from
        .clone()
        .unwrap_or_else(|| a.key_prop.clone())
}

/// What an import wrote, as a `LIKE` pattern on `source_ref`.
pub fn source_like(import_id: Uuid) -> String {
    format!("import:{import_id}@%")
}

/// What exactly `source_ref` wrote, as a `LIKE` pattern.
pub fn source_exact(source_ref: &str) -> String {
    source_ref
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

fn changes(
    before: &Map<String, Value>,
    after: &Map<String, Value>,
) -> BTreeMap<String, ValueChange> {
    after
        .iter()
        .filter(|(k, v)| before.get(*k) != Some(*v))
        .map(|(k, v)| {
            (
                k.clone(),
                ValueChange {
                    from: before.get(k).cloned().unwrap_or(Value::Null),
                    to: v.clone(),
                },
            )
        })
        .collect()
}

/// A link of the run (`from` and `to`: indexes of the deduplicated objects).
struct Pair {
    link_type: String,
    from: usize,
    to: usize,
    valid_from: Option<String>,
    attributes: Map<String, Value>,
    entry: usize,
    /// Set by [`Planned::delta`]: an open link gets only what changed in the
    /// source. Opening one still takes all its attributes.
    changed: Option<Map<String, Value>>,
}

/// What a run's records ask for, deduplicated: objects on (type, key), links on
/// their pair of objects. Sibling rows are merged here, so two plans compare by
/// entity and not by row (pipelines.md §3.6).
#[derive(Default)]
pub struct Planned {
    objs: Vec<Agg>,
    by_key: HashMap<(String, String), usize>,
    pairs: Vec<Pair>,
    seen_pairs: HashMap<(String, usize, usize), usize>,
    /// (link type, object, it is the source) of rows that left the other end
    /// out by its key.
    held: Vec<(String, usize, bool)>,
    planned: usize,
    pub rows: usize,
    pub errors: Vec<RowIssue>,
    pub warnings: Vec<RowIssue>,
    /// Rows are a history read with a cursor (pipelines.md D794): a later row is the
    /// newer state of its object, not a conflict, and its title wins too.
    pub replace: bool,
}

/// A plan as a pipeline keeps it between runs (pipelines.md D1050): the base its
/// next run diffs against, as a sync diffs against the transactions it last applied.
#[derive(Default, serde::Serialize, serde::Deserialize)]
pub struct Base {
    objs: Vec<BaseObj>,
    pairs: Vec<BasePair>,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct BaseObj {
    entry: usize,
    type_key: String,
    key_prop: String,
    key: String,
    title: String,
    titled: bool,
    properties: Map<String, Value>,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct BasePair {
    entry: usize,
    link_type: String,
    from: usize,
    to: usize,
    attributes: Map<String, Value>,
}

impl Base {
    /// This base with `newer` laid over it: what a run without snapshot leaves
    /// as the next base, since its rows may hold only part of the source.
    pub fn merged(self, newer: Base) -> Base {
        let mut out = Base::default();
        let mut at: HashMap<(String, String), usize> = HashMap::new();
        let mut put = |out: &mut Base, o: BaseObj| -> usize {
            let k = (o.type_key.clone(), o.key.clone());
            match at.get(&k) {
                Some(&i) => {
                    out.objs[i] = o;
                    i
                }
                None => {
                    out.objs.push(o);
                    at.insert(k, out.objs.len() - 1);
                    out.objs.len() - 1
                }
            }
        };
        let mut pairs: HashMap<(String, usize, usize), usize> = HashMap::new();
        for b in [self, newer] {
            let index: Vec<usize> = b.objs.into_iter().map(|o| put(&mut out, o)).collect();
            for p in b.pairs {
                let p = BasePair {
                    from: index[p.from],
                    to: index[p.to],
                    ..p
                };
                match pairs.get(&(p.link_type.clone(), p.from, p.to)) {
                    Some(&i) => out.pairs[i] = p,
                    None => {
                        pairs.insert((p.link_type.clone(), p.from, p.to), out.pairs.len());
                        out.pairs.push(p);
                    }
                }
            }
        }
        out
    }
}

/// What the source no longer holds, by key.
#[derive(Default)]
pub struct Gone {
    /// (type, key property, key).
    objects: Vec<(String, String, String)>,
    /// (link type, source type, source key property, source key, same for the target).
    links: Vec<(String, GoneEnd, GoneEnd)>,
}

type GoneEnd = (String, String, String);

/// What a run closes in snapshot mode.
pub enum Closing {
    None,
    /// What this import wrote and the run did not see: needs every key.
    NotSeen,
    /// From a delta, which sees only what changed.
    Gone(Gone),
}

impl Planned {
    /// What this plan keeps for the next run's delta. Taken before [`Planned::delta`],
    /// which drops the unchanged links.
    pub fn base(&self) -> Base {
        Base {
            objs: self
                .objs
                .iter()
                .map(|a| BaseObj {
                    entry: a.entry,
                    type_key: a.type_key.clone(),
                    key_prop: a.key_prop.clone(),
                    key: a.key.clone(),
                    title: a.title.clone(),
                    titled: a.titled,
                    properties: a.properties.clone(),
                })
                .collect(),
            pairs: self
                .pairs
                .iter()
                .map(|p| BasePair {
                    entry: p.entry,
                    link_type: p.link_type.clone(),
                    from: p.from,
                    to: p.to,
                    attributes: p.attributes.clone(),
                })
                .collect(),
        }
    }

    /// A plan that holds a kept base, to diff a run against.
    pub fn from_base(b: &Base) -> Planned {
        let mut p = Planned::default();
        for o in b.objs.iter().cloned() {
            p.by_key
                .insert((o.type_key.clone(), o.key.clone()), p.objs.len());
            p.objs.push(Agg {
                row: 0,
                entry: o.entry,
                type_key: o.type_key,
                key_prop: o.key_prop,
                key: o.key,
                title: o.title,
                titled: o.titled,
                properties: o.properties,
                defaults: Map::new(),
                location: None,
                create: false,
                update: false,
                missing: Default::default(),
                needs: Vec::new(),
                changed: None,
                title_changed: false,
                unchanged: false,
                base: Map::new(),
            });
        }
        for l in b.pairs.iter().cloned() {
            p.seen_pairs
                .insert((l.link_type.clone(), l.from, l.to), p.pairs.len());
            p.pairs.push(Pair {
                link_type: l.link_type,
                from: l.from,
                to: l.to,
                valid_from: None,
                attributes: l.attributes,
                entry: l.entry,
                changed: None,
            });
        }
        p
    }

    /// Plans one record into the run. `max`: objects planned before refusing.
    pub fn push(
        &mut self,
        m: &Mapping,
        schema: &Schema,
        row_no: usize,
        row: &Value,
        max: usize,
    ) -> Result<()> {
        self.rows += 1;
        let plan = match plan_row(m, schema, row_no, row) {
            Ok(p) => p,
            Err(issues) => {
                self.errors.extend(issues);
                return Ok(());
            }
        };
        self.warnings.extend(plan.warnings);
        self.planned += plan.objects.len();
        if self.planned > max {
            return Err(OntologyError::Import {
                code: pnex_core::err_codes::IMPORT_SOURCE_TOO_LARGE,
                args: None,
            });
        }
        let mut local: Vec<usize> = Vec::with_capacity(plan.objects.len());
        for o in plan.objects {
            let needs: Vec<usize> = o.needs.iter().map(|n| local[*n]).collect();
            let k = (o.type_key.clone(), o.key.clone());
            let idx = match self.by_key.get(&k) {
                Some(&idx) => {
                    // A later record completes or overrides the first one.
                    let a = &mut self.objs[idx];
                    for (p, v) in o.properties {
                        if !self.replace && a.properties.get(&p).is_some_and(|old| *old != v) {
                            self.warnings.push(RowIssue {
                                row: row_no,
                                column: p.clone(),
                                token: "conflict".into(),
                            });
                        }
                        a.properties.insert(p, v);
                    }
                    if o.titled && (!a.titled || self.replace) {
                        a.title = o.title;
                        a.titled = true;
                    }
                    for (p, v) in o.defaults {
                        a.defaults.entry(p).or_insert(v);
                    }
                    a.location = a.location.or(o.location);
                    a.create |= o.create;
                    a.update |= o.update;
                    a.needs.extend(needs);
                    idx
                }
                None => {
                    self.by_key.insert(k, self.objs.len());
                    self.objs.push(Agg {
                        row: row_no,
                        entry: o.entry,
                        type_key: o.type_key,
                        key_prop: o.key_prop,
                        key: o.key,
                        title: o.title,
                        titled: o.titled,
                        properties: o.properties,
                        defaults: o.defaults,
                        location: o.location,
                        create: o.create,
                        update: o.update,
                        missing: o.missing,
                        needs,
                        changed: None,
                        title_changed: true,
                        unchanged: false,
                        base: Map::new(),
                    });
                    self.objs.len() - 1
                }
            };
            local.push(idx);
        }
        self.held.extend(
            plan.held
                .into_iter()
                .map(|h| (h.link_type, local[h.end], h.is_source)),
        );
        for l in plan.links {
            let (from, to) = (local[l.from], local[l.to]);
            let Some(&at) = self.seen_pairs.get(&(l.link_type.clone(), from, to)) else {
                self.seen_pairs
                    .insert((l.link_type.clone(), from, to), self.pairs.len());
                self.pairs.push(Pair {
                    link_type: l.link_type,
                    from,
                    to,
                    valid_from: l.valid_from,
                    attributes: l.attributes,
                    entry: l.entry,
                    changed: None,
                });
                continue;
            };
            // The same pair again (two SIRET of one SIREN): merge its attributes.
            let rule = m.links.get(l.entry).map(|lm| &lm.on_conflict);
            let first = &mut self.pairs[at].attributes;
            for (k, v) in l.attributes {
                match first.get(&k) {
                    None => {
                        first.insert(k, v);
                    }
                    Some(old) if *old == v => {}
                    Some(_) => match rule.and_then(|r| r.get(&k)) {
                        Some(merged) => {
                            first.insert(k, merged.clone());
                        }
                        None => self.warnings.push(RowIssue {
                            row: row_no,
                            column: k,
                            token: "conflict".into(),
                        }),
                    },
                }
            }
        }
        Ok(())
    }

    fn pair_key(&self, p: &Pair) -> (String, (String, String), (String, String)) {
        let end = |i: usize| (self.objs[i].type_key.clone(), self.objs[i].key.clone());
        (p.link_type.clone(), end(p.from), end(p.to))
    }

    /// Keeps what changed since `base`, the plan of the transactions last
    /// applied (D577, Q-P6): an edit in the ontology survives until the source
    /// changes that value. Objects left only as link ends or needs write nothing.
    /// Returns what `base` held and this plan no longer does.
    ///
    /// A plan depends on the source, but what it could write also depends on the
    /// ontology: `skipped` names what the reference run planned and left out for
    /// lack of an object it needs. Those are not applied, whatever `base` says.
    pub fn delta(&mut self, m: &Mapping, base: &Planned, skipped: &HashSet<String>) -> Gone {
        let mut keep = vec![false; self.objs.len()];
        let mut retried = vec![false; self.objs.len()];
        for (i, a) in self.objs.iter_mut().enumerate() {
            retried[i] = skipped.contains(&skipped_key(&a.type_key, &a.key));
            let found = base.by_key.get(&(a.type_key.clone(), a.key.clone()));
            let Some(&b) = found.filter(|_| !retried[i]) else {
                keep[i] = true;
                continue;
            };
            let old = &base.objs[b];
            let changed: Map<String, Value> = a
                .properties
                .iter()
                .filter(|(k, v)| old.properties.get(*k) != Some(*v))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            let fields = &m.objects[a.entry].properties;
            a.base = changed
                .keys()
                .filter(|k| fields.get(*k).is_some_and(|f| f.person_wins))
                .filter_map(|k| Some((k.clone(), old.properties.get(k)?.clone())))
                .collect();
            a.title_changed = a.titled && (!old.titled || old.title != a.title);
            if changed.is_empty() && !a.title_changed {
                // Unchanged: closed or archived in the ontology, it stays so.
                a.create = false;
                a.update = false;
                a.missing = pnex_core::ontology::import::Missing::Skip;
                a.unchanged = true;
            } else {
                keep[i] = true;
            }
            a.changed = Some(changed);
        }
        let base_pairs: HashMap<_, &Pair> =
            base.pairs.iter().map(|p| (base.pair_key(p), p)).collect();
        let keys: Vec<_> = self.pairs.iter().map(|p| self.pair_key(p)).collect();
        let current: HashSet<_> = keys.iter().cloned().collect();
        let mut pairs = Vec::new();
        for (mut p, key) in std::mem::take(&mut self.pairs).into_iter().zip(keys) {
            let retry = retried[p.from] || retried[p.to];
            if let Some(old) = base_pairs.get(&key).filter(|_| !retry) {
                let changed: Map<String, Value> = p
                    .attributes
                    .iter()
                    .filter(|(k, v)| old.attributes.get(*k) != Some(*v))
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect();
                if changed.is_empty() {
                    continue;
                }
                p.changed = Some(changed);
            }
            keep[p.from] = true;
            keep[p.to] = true;
            pairs.push(p);
        }
        // Held ends decide which links stay open: the closing reads them.
        for (_, at, _) in &self.held {
            keep[*at] = true;
        }
        // What a kept object needs decides whether it is written.
        for i in (0..self.objs.len()).rev() {
            if keep[i] {
                for n in &self.objs[i].needs {
                    keep[*n] = true;
                }
            }
        }
        let gone = Gone {
            objects: base
                .objs
                .iter()
                .filter(|o| {
                    !self
                        .by_key
                        .contains_key(&(o.type_key.clone(), o.key.clone()))
                        && m.objects
                            .get(o.entry)
                            .is_some_and(|e| e.close_missing && e.create)
                })
                .map(|o| (o.type_key.clone(), o.key_prop.clone(), o.key.clone()))
                .collect(),
            links: base
                .pairs
                .iter()
                .filter(|p| {
                    !current.contains(&base.pair_key(p))
                        && m.links.get(p.entry).is_some_and(|l| l.close_missing)
                })
                .map(|p| {
                    let end = |i: usize| {
                        let o = &base.objs[i];
                        (o.type_key.clone(), o.key_prop.clone(), o.key.clone())
                    };
                    (p.link_type.clone(), end(p.from), end(p.to))
                })
                .collect(),
        };
        // Indexes change: only what is kept reaches the database.
        let mut at = vec![usize::MAX; self.objs.len()];
        let mut next = 0;
        for (i, k) in keep.iter().enumerate() {
            if *k {
                at[i] = next;
                next += 1;
            }
        }
        let mut i = 0;
        self.objs.retain(|_| {
            i += 1;
            keep[i - 1]
        });
        for a in &mut self.objs {
            for n in &mut a.needs {
                *n = at[*n];
            }
        }
        for p in &mut pairs {
            p.from = at[p.from];
            p.to = at[p.to];
        }
        self.pairs = pairs;
        for h in &mut self.held {
            h.1 = at[h.1];
        }
        gone
    }
}

/// The lookup of objects by key: by a property, by a key of several
/// properties (`unique_with`), by their id (`@id`), or by their identity in
/// an outside system (`@external:<system>`, D369; the system is `$3` after
/// its prefix).
pub(super) fn key_sql(
    s: &OrgSchema,
    type_key: &str,
    key_prop: &str,
    by_property: &'static str,
) -> String {
    let composite = s
        .object_type(type_key)
        .and_then(|t| t.properties.iter().find(|p| p.key == key_prop))
        .and_then(pnex_core::ontology::schema::natural_key_sql);
    if let Some(e) = composite {
        return by_property
            .replace("properties ->> $3 AS k", &format!("{e} AS k"))
            .replace(
                "properties ->> $3 = ANY($4)",
                &format!("($3 = $3 AND {e} = ANY($4))"),
            );
    }
    if pnex_core::ontology::external::external_system(key_prop).is_some() {
        let system = format!(
            "substr($3, {})",
            pnex_core::ontology::external::EXTERNAL_KEY_PREFIX.len() + 1
        );
        return by_property
            .replace(
                "properties ->> $3 AS k",
                &format!(
                    "(SELECT x.external_id FROM external_ids x WHERE x.object_id = objects.id \
                       AND x.system = {system}) AS k"
                ),
            )
            .replace(
                "properties ->> $3 = ANY($4)",
                &format!(
                    "id IN (SELECT x.object_id FROM external_ids x WHERE x.org_id = $1 \
                       AND x.system = {system} AND x.external_id = ANY($4))"
                ),
            );
    }
    match key_prop {
        pnex_core::ontology::import::OBJECT_ID_KEY => by_property
            .replace("properties ->> $3 AS k", "id::text AS k")
            .replace(
                "properties ->> $3 = ANY($4)",
                "($3 = $3 AND id::text = ANY($4))",
            ),
        _ => by_property.to_string(),
    }
}

/// Diffs a plan against the org's ontology. Also returns what it planned and
/// could not write, for lack of an object it needs.
pub async fn against<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    source: &str,
    s: &OrgSchema,
    m: &Mapping,
    planned: Planned,
    closing: Closing,
) -> Result<(ImportDiff, Vec<String>)> {
    let Planned {
        mut objs,
        pairs: planned_links,
        held,
        rows,
        errors,
        warnings,
        ..
    } = planned;
    let mut diff = ImportDiff {
        rows,
        errors,
        warnings,
        ..Default::default()
    };

    // Existing objects, one query per type and batch of keys.
    let mut live: HashMap<(String, String), Live> = HashMap::new();
    let mut groups: BTreeMap<(String, String), Vec<String>> = BTreeMap::new();
    for a in &objs {
        groups
            .entry((a.type_key.clone(), a.key_prop.clone()))
            .or_default()
            .push(a.key.clone());
    }
    for ((type_key, key_prop), keys) in &groups {
        for chunk in keys.chunks(BATCH) {
            let found = Live::find_by_statement(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                key_sql(
                    s,
                    type_key,
                    key_prop,
                    "SELECT id, title, version, properties, properties ->> $3 AS k FROM objects \
                     WHERE org_id = $1 AND type_key = $2 AND valid_to IS NULL \
                       AND properties ->> $3 = ANY($4)",
                ),
                [
                    org_id.into(),
                    type_key.clone().into(),
                    key_prop.clone().into(),
                    chunk.to_vec().into(),
                ],
            ))
            .all(db)
            .await?;
            for o in found {
                live.insert((type_key.clone(), o.k.clone()), o);
            }
        }
    }

    let mut ends: Vec<End> = Vec::with_capacity(objs.len());
    // Per creation: its end, row and key column.
    let mut created_at: Vec<(usize, usize, String)> = Vec::new();
    // Consumed: a creation takes the planned document, not a copy.
    for a in objs.iter_mut() {
        let def = s.object_type(&a.type_key);
        let label = format!("{} {}", a.type_key, a.key);
        // Needs an object that resolved to none (a skipped lookup): left out.
        // A need first seen later than this object counts as resolved.
        if !a.needs.is_empty()
            && a.needs
                .iter()
                .all(|n| matches!(ends.get(*n), Some(End::Missing)))
        {
            ends.push(End::Missing);
            continue;
        }
        match live.get(&(a.type_key.clone(), a.key.clone())) {
            Some(o) => {
                ends.push(End::Existing(o.id, o.title.clone()));
                if !a.update {
                    continue;
                }
                let before = o.properties.as_object().cloned().unwrap_or_default();
                let mut ch = changes(&before, a.changed.as_ref().unwrap_or(&a.properties));
                // A person changed it since the last run: the source proposes (D1452).
                let proposed: BTreeMap<String, ValueChange> = a
                    .base
                    .iter()
                    .filter(|(k, wrote)| before.get(*k) != Some(*wrote))
                    .filter_map(|(k, _)| Some((k.clone(), ch.remove(k)?)))
                    .collect();
                let new_title =
                    (a.titled && a.title_changed && a.title != o.title).then(|| a.title.clone());
                if !ch.is_empty() || new_title.is_some() || !proposed.is_empty() {
                    diff.updated.push(DiffUpdate {
                        id: o.id.to_string(),
                        type_key: a.type_key.clone(),
                        key: a.key.clone(),
                        title: o.title.clone(),
                        version: o.version,
                        new_title,
                        changes: ch,
                        proposed,
                    });
                }
            }
            None if !a.create && a.missing == pnex_core::ontology::import::Missing::Skip => {
                ends.push(End::Missing);
            }
            None if !a.create => {
                ends.push(End::Missing);
                diff.errors.push(RowIssue {
                    row: a.row,
                    column: key_column(m, a),
                    token: FIELD_UNKNOWN_KEY.into(),
                });
            }
            None => {
                // A creation carries the whole document: `required` now.
                let mut doc = std::mem::take(&mut a.defaults);
                doc.extend(std::mem::take(&mut a.properties));
                let full = def
                    .map(|d| check_values(&d.properties, &doc))
                    .unwrap_or(Ok(Map::new()));
                let pin = a.type_key == pnex_core::resources::KIND_MAP_PIN;
                // A register site without coordinates is left out, its row
                // kept (partners.md D406): a warning, not an error.
                if pin && full.is_ok() && a.location.is_none() {
                    ends.push(End::Missing);
                    diff.warnings.push(RowIssue {
                        row: a.row,
                        column: "location".into(),
                        token: FIELD_REQUIRED.into(),
                    });
                    continue;
                }
                if let Err((column, token)) = &full {
                    let (column, token) = (column.clone(), token.clone());
                    ends.push(End::Missing);
                    diff.errors.push(RowIssue {
                        row: a.row,
                        column,
                        token,
                    });
                    continue;
                }
                ends.push(End::Created(diff.created.len(), label));
                created_at.push((ends.len() - 1, a.row, key_column(m, a)));
                diff.created.push(DiffCreate {
                    type_key: a.type_key.clone(),
                    key_prop: a.key_prop.clone(),
                    key: a.key.clone(),
                    title: a.title.clone(),
                    properties: doc,
                    location: a.location.map(|(lat, lon)| [lat, lon]),
                });
            }
        }
    }

    // Left out in the preview already, so that it and the run count the same.
    // The write checks again, for an opposition recorded in between.
    let to_create: Vec<_> = diff
        .created
        .iter()
        .map(|c| (c.type_key.clone(), c.properties.clone()))
        .collect();
    let opposed = super::super::opposition::opposed_creations(db, s, org_id, &to_create).await?;
    drop(to_create);
    if !opposed.is_empty() {
        let mut kept = 0;
        for (i, (end, row, column)) in created_at.into_iter().enumerate() {
            if opposed.contains(&i) {
                ends[end] = End::Opposed;
                diff.warnings.push(RowIssue {
                    row,
                    column,
                    token: FIELD_OPPOSED_CONTACT.into(),
                });
            } else {
                if let End::Created(at, _) = &mut ends[end] {
                    *at = kept;
                }
                kept += 1;
            }
        }
        let mut i = 0;
        diff.created.retain(|_| {
            i += 1;
            !opposed.contains(&(i - 1))
        });
    }

    let skipped: Vec<String> = objs
        .iter()
        .zip(&ends)
        .filter(|(a, e)| !a.unchanged && matches!(e, End::Missing))
        .map(|(a, _)| skipped_key(&a.type_key, &a.key))
        .collect();
    drop((objs, live));

    // Open links among the existing ends of the run.
    let existing: Vec<Uuid> = ends
        .iter()
        .filter_map(|e| match e {
            End::Existing(id, _) => Some(*id),
            _ => None,
        })
        .collect();
    let relations: Vec<String> = m.links.iter().map(|l| l.link_type.clone()).collect();
    let symmetric = |key: &str| s.link_type(key).is_some_and(|l| l.symmetric);
    let mut opened_pairs: HashSet<(String, usize, usize)> = HashSet::new();
    let mut open: HashMap<(String, Uuid, Uuid), Edge> = HashMap::new();
    for chunk in existing.chunks(BATCH) {
        let found = Edge::find_by_statement(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT id, relation, source_object_id, target_object_id, attributes FROM resource_edges \
             WHERE org_id = $1 AND valid_to IS NULL AND relation = ANY($2) \
               AND source_object_id = ANY($3) AND target_object_id IS NOT NULL",
            [
                org_id.into(),
                relations.clone().into(),
                chunk.to_vec().into(),
            ],
        ))
        .all(db)
        .await?;
        for e in found {
            // The file may name the ends of a symmetric link either way.
            if symmetric(&e.relation) {
                let back = (e.relation.clone(), e.target_object_id, e.source_object_id);
                open.insert(back, e.clone());
            }
            open.insert(
                (e.relation.clone(), e.source_object_id, e.target_object_id),
                e,
            );
        }
    }
    let mut kept: HashSet<i64> = HashSet::new();
    let end_of = |e: &End| match e {
        End::Existing(id, label) => Some(DiffEnd {
            id: Some(id.to_string()),
            created: None,
            label: label.clone(),
        }),
        End::Created(i, label) => Some(DiffEnd {
            id: None,
            created: Some(*i),
            label: label.clone(),
        }),
        End::Missing | End::Opposed => None,
    };
    for pair in planned_links {
        let Pair {
            link_type,
            from,
            to,
            valid_from,
            attributes,
            entry,
            changed,
        } = pair;
        let (Some(f), Some(t)) = (end_of(&ends[from]), end_of(&ends[to])) else {
            continue;
        };
        if let (End::Existing(fid, fl), End::Existing(tid, tl)) = (&ends[from], &ends[to]) {
            if let Some(e) = open.get(&(link_type.clone(), *fid, *tid)) {
                kept.insert(e.id);
                let before = e.attributes.as_object().cloned().unwrap_or_default();
                let after = changed.unwrap_or(attributes);
                let ch = changes(&before, &after);
                if !ch.is_empty() {
                    let mut merged = before;
                    merged.extend(after);
                    diff.links_updated.push(DiffLinkUpdate {
                        id: e.id,
                        link_type,
                        label: format!("{fl} → {tl}"),
                        attributes: merged,
                        changes: ch,
                    });
                }
                continue;
            }
        }
        // `create: false`: this import only completes open links.
        if m.links.get(entry).is_some_and(|l| !l.create) {
            continue;
        }
        if symmetric(&link_type)
            && !opened_pairs.insert((link_type.clone(), from.min(to), from.max(to)))
        {
            continue;
        }
        diff.links_opened.push(DiffLink {
            link_type,
            from: f,
            to: t,
            valid_from,
            attributes,
            propose: m.links.get(entry).is_some_and(|l| l.propose),
        });
    }

    drop(open);
    if matches!(closing, Closing::None) {
        return Ok((diff, skipped));
    }
    let (edges, others) = held_links(db, org_id, source, &held, &ends).await?;
    kept.extend(edges);
    match closing {
        Closing::Gone(gone) => {
            close_gone(db, s, org_id, source, gone, &others, &kept, &mut diff).await?;
        }
        _ => close_missing(db, org_id, source, m, &ends, &others, &kept, &mut diff).await?,
    }
    Ok((diff, skipped))
}

/// Ids of live objects by (type, key).
async fn ids_of<C: ConnectionTrait>(
    db: &C,
    s: &OrgSchema,
    org_id: i64,
    ends: &[&GoneEnd],
) -> Result<HashMap<(String, String), Uuid>> {
    let mut groups: BTreeMap<(&str, &str), Vec<String>> = BTreeMap::new();
    for (type_key, key_prop, key) in ends {
        groups
            .entry((type_key, key_prop))
            .or_default()
            .push(key.clone());
    }
    let mut out = HashMap::new();
    for ((type_key, key_prop), mut keys) in groups {
        keys.sort_unstable();
        keys.dedup();
        for chunk in keys.chunks(BATCH) {
            let rows = db
                .query_all_raw(Statement::from_sql_and_values(
                    DatabaseBackend::Postgres,
                    key_sql(
                        s,
                        type_key,
                        key_prop,
                        "SELECT id, properties ->> $3 AS k FROM objects \
                         WHERE org_id = $1 AND type_key = $2 AND valid_to IS NULL \
                           AND properties ->> $3 = ANY($4)",
                    ),
                    [
                        org_id.into(),
                        type_key.into(),
                        key_prop.into(),
                        chunk.to_vec().into(),
                    ],
                ))
                .await?;
            for r in rows {
                out.insert(
                    (type_key.to_string(), r.try_get::<String>("", "k")?),
                    r.try_get::<Uuid>("", "id")?,
                );
            }
        }
    }
    Ok(out)
}

/// Snapshot from a delta: what this import wrote and the source dropped since
/// the transactions last applied. `held_objects` and `kept` stay open.
async fn close_gone<C: ConnectionTrait>(
    db: &C,
    s: &OrgSchema,
    org_id: i64,
    source: &str,
    gone: Gone,
    held_objects: &[Uuid],
    kept: &HashSet<i64>,
    diff: &mut ImportDiff,
) -> Result<()> {
    let like = source.to_string();
    let ends: Vec<&GoneEnd> = gone
        .objects
        .iter()
        .chain(gone.links.iter().flat_map(|(_, a, b)| [a, b]))
        .collect();
    let ids = ids_of(db, s, org_id, &ends).await?;
    let id_of = |e: &GoneEnd| ids.get(&(e.0.clone(), e.2.clone())).copied();
    let objects: Vec<Uuid> = gone
        .objects
        .iter()
        .filter_map(id_of)
        .filter(|id| !held_objects.contains(id))
        .collect();
    for chunk in objects.chunks(BATCH) {
        let rows = GoneRow::find_by_statement(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT id::text AS id, type_key, title AS label FROM objects \
             WHERE org_id = $1 AND valid_to IS NULL AND source_ref LIKE $2 AND id = ANY($3)",
            [org_id.into(), like.clone().into(), chunk.to_vec().into()],
        ))
        .all(db)
        .await?;
        diff.closed.extend(rows.into_iter().map(|g| DiffClose {
            kind: "object".into(),
            id: g.id,
            type_key: g.type_key,
            label: g.label,
        }));
    }
    let mut by_relation: BTreeMap<&str, (Vec<Uuid>, Vec<Uuid>)> = BTreeMap::new();
    for (relation, from, to) in &gone.links {
        if let (Some(f), Some(t)) = (id_of(from), id_of(to)) {
            let e = by_relation.entry(relation).or_default();
            e.0.push(f);
            e.1.push(t);
        }
    }
    let kept: Vec<i64> = kept.iter().copied().collect();
    for (relation, (from, to)) in by_relation {
        for (f, t) in from.chunks(BATCH).zip(to.chunks(BATCH)) {
            let rows = GoneRow::find_by_statement(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "SELECT e.id::text AS id, e.relation AS type_key, \
                        coalesce(s.title, '') || ' → ' || coalesce(t.title, '') AS label \
                 FROM unnest($4::uuid[], $5::uuid[]) AS p(a, b) \
                 JOIN resource_edges e ON e.source_object_id = p.a AND e.target_object_id = p.b \
                 LEFT JOIN objects s ON s.id = e.source_object_id \
                 LEFT JOIN objects t ON t.id = e.target_object_id \
                 WHERE e.org_id = $1 AND e.valid_to IS NULL AND e.relation = $2 \
                   AND e.source_ref LIKE $3 AND NOT (e.id = ANY($6))",
                [
                    org_id.into(),
                    relation.into(),
                    like.clone().into(),
                    f.to_vec().into(),
                    t.to_vec().into(),
                    kept.clone().into(),
                ],
            ))
            .all(db)
            .await?;
            diff.closed.extend(rows.into_iter().map(|g| DiffClose {
                kind: "link".into(),
                id: g.id,
                type_key: g.type_key,
                label: g.label,
            }));
        }
    }
    Ok(())
}

#[derive(Debug, FromQueryResult)]
struct GoneRow {
    id: String,
    type_key: String,
    label: String,
}

/// Links this import wrote on the ends rows still know when they left the
/// other end out by its key (`invalid: skip`), and those other ends: the
/// run cannot tell them gone.
async fn held_links<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    source: &str,
    held: &[(String, usize, bool)],
    ends: &[End],
) -> Result<(Vec<i64>, Vec<Uuid>)> {
    let mut groups: BTreeMap<(&str, bool), Vec<Uuid>> = BTreeMap::new();
    for (link_type, at, is_source) in held {
        if let Some(End::Existing(id, _)) = ends.get(*at) {
            groups
                .entry((link_type.as_str(), *is_source))
                .or_default()
                .push(*id);
        }
    }
    let (mut edges, mut others) = (Vec::new(), Vec::new());
    for ((relation, is_source), mut ids) in groups {
        ids.sort_unstable();
        ids.dedup();
        let (known, other) = if is_source {
            ("source_object_id", "target_object_id")
        } else {
            ("target_object_id", "source_object_id")
        };
        for chunk in ids.chunks(BATCH) {
            let rows = db
                .query_all_raw(Statement::from_sql_and_values(
                    DatabaseBackend::Postgres,
                    format!(
                        "SELECT id, {other} AS other FROM resource_edges \
                         WHERE org_id = $1 AND valid_to IS NULL AND relation = $2 \
                           AND source_ref LIKE $3 AND {known} = ANY($4)"
                    ),
                    [
                        org_id.into(),
                        relation.into(),
                        source.into(),
                        chunk.to_vec().into(),
                    ],
                ))
                .await?;
            for r in rows {
                edges.push(r.try_get::<i64>("", "id")?);
                others.extend(r.try_get::<Option<Uuid>>("", "other")?);
            }
        }
    }
    Ok((edges, others))
}

/// Snapshot: what this import wrote before and the run no longer holds
/// (`held`: objects kept whatever the run holds).
#[allow(clippy::too_many_arguments)]
async fn close_missing<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    source: &str,
    m: &Mapping,
    ends: &[End],
    held: &[Uuid],
    kept: &HashSet<i64>,
    diff: &mut ImportDiff,
) -> Result<()> {
    let seen: Vec<Uuid> = ends
        .iter()
        .filter_map(|e| match e {
            End::Existing(id, _) => Some(*id),
            _ => None,
        })
        .chain(held.iter().copied())
        .collect();
    let types: Vec<String> = m
        .objects
        .iter()
        .filter(|o| o.close_missing && o.create)
        .map(|o| o.type_key.clone())
        .collect();
    if !types.is_empty() {
        let gone = GoneRow::find_by_statement(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT id::text AS id, type_key, title AS label FROM objects \
             WHERE org_id = $1 AND valid_to IS NULL AND type_key = ANY($2) \
               AND source_ref LIKE $3 AND NOT (id = ANY($4))",
            [org_id.into(), types.into(), source.into(), seen.into()],
        ))
        .all(db)
        .await?;
        diff.closed.extend(gone.into_iter().map(|g| DiffClose {
            kind: "object".into(),
            id: g.id,
            type_key: g.type_key,
            label: g.label,
        }));
    }
    let relations: Vec<String> = m
        .links
        .iter()
        .filter(|l| l.close_missing)
        .map(|l| l.link_type.clone())
        .collect();
    if !relations.is_empty() {
        let kept: Vec<i64> = kept.iter().copied().collect();
        let gone = GoneRow::find_by_statement(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT e.id::text AS id, e.relation AS type_key, \
                    coalesce(s.title, '') || ' → ' || coalesce(t.title, '') AS label \
             FROM resource_edges e \
             LEFT JOIN objects s ON s.id = e.source_object_id \
             LEFT JOIN objects t ON t.id = e.target_object_id \
             WHERE e.org_id = $1 AND e.valid_to IS NULL AND e.relation = ANY($2) \
               AND e.source_ref LIKE $3 AND NOT (e.id = ANY($4))",
            [org_id.into(), relations.into(), source.into(), kept.into()],
        ))
        .all(db)
        .await?;
        diff.closed.extend(gone.into_iter().map(|g| DiffClose {
            kind: "link".into(),
            id: g.id,
            type_key: g.type_key,
            label: g.label,
        }));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{Base, BaseObj, BasePair};
    use serde_json::{json, Map, Value};

    fn obj(key: &str, label: &str) -> BaseObj {
        let Value::Object(properties) = json!({ "code": key, "label": label }) else {
            unreachable!()
        };
        BaseObj {
            entry: 0,
            type_key: "vault".into(),
            key_prop: "code".into(),
            key: key.into(),
            title: String::new(),
            titled: false,
            properties,
        }
    }

    fn pair(from: usize, to: usize, note: &str) -> BasePair {
        let mut attributes = Map::new();
        attributes.insert("note".into(), note.into());
        BasePair {
            entry: 0,
            link_type: "near".into(),
            from,
            to,
            attributes,
        }
    }

    #[test]
    fn a_partial_run_lays_over_the_kept_base() {
        let old = Base {
            objs: vec![obj("A", "a"), obj("B", "b")],
            pairs: vec![pair(0, 1, "old")],
        };
        // The newer run holds B (changed) and C, and the A–B link again.
        let newer = Base {
            objs: vec![obj("B", "b2"), obj("C", "c"), obj("A", "a")],
            pairs: vec![pair(2, 0, "new")],
        };
        let m = old.merged(newer);
        let labels: Vec<(&str, &str)> = m
            .objs
            .iter()
            .map(|o| (o.key.as_str(), o.properties["label"].as_str().unwrap()))
            .collect();
        assert_eq!(labels, [("A", "a"), ("B", "b2"), ("C", "c")]);
        // One A–B link, the newer one, its ends in the merged indexes.
        assert_eq!(m.pairs.len(), 1);
        assert_eq!((m.pairs[0].from, m.pairs[0].to), (0, 1));
        assert_eq!(m.pairs[0].attributes["note"], "new");
    }
}
