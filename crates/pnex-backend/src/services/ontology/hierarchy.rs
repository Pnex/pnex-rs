//! Hierarchies (partners.md D305): trees computed at read time on the
//! links a pack declares, never containment (D180 keeps one parent). A
//! node reached from several parents appears under each one, marked with
//! the others; links are read valid at an instant (D179).

use std::collections::{HashMap, HashSet};

use pnex_core::ontology::api::{
    AroundGroup, Hierarchy, HierarchyNode, HierarchyStep, HierarchyView, InheritedLink, MarkCount,
    NodeMark, PropertyTotal, SharedOutcome, SharedPeer, TallyCount,
};
use sea_orm::prelude::DateTimeWithTimeZone;
use sea_orm::{
    ColumnTrait, Condition, DatabaseConnection, EntityTrait, PaginatorTrait, QueryFilter,
    QueryOrder, QuerySelect,
};
use uuid::Uuid;

use super::{links, objects, packs, Result};
use crate::models::_entities::resource_edges;

pub const DEPTH_MAX: u32 = 6;
pub const NODES_MAX: usize = 500;
/// Links or peers listed per group around the opened object; `total` says the rest.
const AROUND_MAX: usize = 50;
/// Links read to find who shares an object with the opened one.
const SHARED_EDGES_MAX: u64 = 5000;

/// The tree of `key` (the first installed hierarchy by default) from `root`, or from the
/// top of what `root` belongs to when the hierarchy climbs (`up`).
/// `hide` masks the titles of the other parents (`also_under`) the caller
/// may not read (D443); the nodes are masked by the caller.
pub async fn tree(
    db: &DatabaseConnection,
    org_id: i64,
    root: Uuid,
    key: Option<&str>,
    at: Option<DateTimeWithTimeZone>,
    valid_at: Option<DateTimeWithTimeZone>,
    hide: super::redact::Redaction,
) -> Result<HierarchyView> {
    let root_row = objects::find(db, org_id, root).await?;
    let hierarchies = packs::hierarchies(db, org_id).await?;
    let s = super::schema(db, org_id).await?;
    // Can every `up` step leave an object of this type? Then the tree is about it.
    let climbs = |h: &&Hierarchy| {
        !h.up.is_empty()
            && h.up.iter().all(|step| {
                s.link_type(&step.link).is_some_and(|l| match step.inverse {
                    false => l.from_types.contains(&root_row.type_key),
                    true => l.to_types.contains(&root_row.type_key),
                })
            })
    };
    let Some(h) = (match key {
        Some(k) => hierarchies.iter().find(|h| h.key == k),
        None => hierarchies
            .iter()
            .find(climbs)
            .or_else(|| hierarchies.first()),
    })
    .cloned() else {
        return Ok(HierarchyView {
            hierarchies,
            ..Default::default()
        });
    };
    // A given instant reads the links as known then (D913), not today's rows.
    // `valid_at` alone: today's knowledge about that instant (D912).
    let at_cond = match at {
        Some(t) => links::known_at(t, valid_at.unwrap_or(t)),
        None => links::valid_at(valid_at.unwrap_or_else(|| chrono::Utc::now().into())),
    };
    let at_cond = match hide.rules() {
        [] => at_cond,
        rules => at_cond.add(super::row_policies::both_ends_cond(rules)),
    };
    let above = climb(db, org_id, root, &h.up, &at_cond).await?;
    let under: HashSet<Uuid> = above.values().flatten().map(|(c, _)| *c).collect();
    let mut tops: Vec<Uuid> = above
        .keys()
        .copied()
        .filter(|p| !under.contains(p))
        .collect();
    tops.sort_unstable();
    // Nothing above, or parents in a loop: the object is its own top.
    if tops.is_empty() {
        tops.push(root);
    }
    let mut starts = tops.clone();
    if !starts.contains(&root) {
        starts.push(root);
    }
    let (mut children, truncated) = expand(db, org_id, &starts, &h.steps, &at_cond).await?;
    // The way down to the opened object comes first: a cap never cuts it.
    for (parent, path) in &above {
        let of = children.entry(*parent).or_default();
        of.retain(|(c, _)| !path.iter().any(|(p, _)| p == c));
        of.splice(0..0, path.iter().cloned());
    }
    let ids: HashSet<Uuid> = children
        .values()
        .flatten()
        .map(|(c, _)| *c)
        .chain(tops.iter().copied())
        .collect();
    let rows = links::refs_at(db, org_id, ids.clone(), at).await?;
    let hidden = hide.title_hidden_types(&s);
    let title = |id: &Uuid| match rows.get(id) {
        Some(o) if hidden.contains(&o.type_key) => super::redact::masked(&id.to_string()),
        Some(o) => o.title.clone(),
        None => String::new(),
    };
    let marks = |id: &Uuid| -> Vec<NodeMark> {
        let Some(row) = rows.get(id) else {
            return Vec::new();
        };
        let Some(def) = s.object_type(&row.type_key) else {
            return Vec::new();
        };
        def.properties
            .iter()
            .filter_map(|p| {
                let v = row.properties.get(&p.key)?;
                let value = v.as_str()?.to_string();
                Some(NodeMark {
                    property: p.key.clone(),
                    color: p.color_of(v)?.to_string(),
                    labels: p.labels.get(&value).cloned().unwrap_or_default(),
                    value,
                })
            })
            .collect()
    };
    let covered = covered(db, org_id, &h, &ids, &at_cond).await?;
    let white = |id: &Uuid| {
        h.coverage.as_ref().is_some_and(|c| {
            *id != root
                && !covered.contains(id)
                && !rows.get(id).is_some_and(|r| {
                    c.values.iter().any(|(k, vs)| {
                        r.properties
                            .get(k)
                            .and_then(|v| v.as_str())
                            .is_some_and(|v| vs.iter().any(|x| x == v))
                    })
                })
        })
    };
    let mut parents: HashMap<Uuid, Vec<Uuid>> = HashMap::new();
    for (p, cs) in &children {
        for (c, _) in cs {
            parents.entry(*c).or_default().push(*p);
        }
    }
    let mut nodes: Vec<HierarchyNode> = Vec::new();
    // Depth first; a node already on the path is not expanded again (cycle).
    // A top is its own parent, at depth 0.
    let mut stack: Vec<(Uuid, Uuid, String, u32, Vec<Uuid>)> = tops
        .iter()
        .rev()
        .map(|t| (*t, *t, String::new(), 0, Vec::new()))
        .collect();
    let mut cut = truncated;
    while let Some((id, parent, link, depth, path)) = stack.pop() {
        if nodes.len() >= NODES_MAX {
            cut = true;
            break;
        }
        let Some(row) = rows.get(&id) else {
            continue;
        };
        nodes.push(HierarchyNode {
            id: id.to_string(),
            type_key: row.type_key.clone(),
            title: row.title.clone(),
            current: !h.up.is_empty() && id == root,
            depth,
            link,
            also_under: parents
                .get(&id)
                .into_iter()
                .flatten()
                .filter(|p| **p != parent)
                .map(title)
                .collect(),
            marks: marks(&id),
            white_space: white(&id),
        });
        if path.contains(&id) || depth >= DEPTH_MAX {
            continue;
        }
        let mut next = path.clone();
        next.push(id);
        for (c, l) in children.get(&id).into_iter().flatten().rev() {
            if !next.contains(c) {
                stack.push((*c, id, l.clone(), depth + 1, next.clone()));
            }
        }
    }
    // Coverage of the tree (D330): each node once, however many parents.
    let mut once: HashSet<&str> = HashSet::new();
    let distinct: Vec<&HierarchyNode> = nodes.iter().filter(|n| once.insert(&n.id)).collect();
    let mut counts: Vec<MarkCount> = Vec::new();
    for m in distinct.iter().flat_map(|n| &n.marks) {
        match counts
            .iter_mut()
            .find(|c| c.property == m.property && c.value == m.value)
        {
            Some(c) => c.count += 1,
            None => counts.push(MarkCount {
                property: m.property.clone(),
                value: m.value.clone(),
                color: m.color.clone(),
                labels: m.labels.clone(),
                count: 1,
            }),
        }
    }
    let totals = h
        .sums
        .iter()
        .map(|k| PropertyTotal {
            property: k.clone(),
            total: distinct
                .iter()
                .filter_map(|n| Uuid::parse_str(&n.id).ok())
                .filter_map(|id| rows.get(&id)?.properties.get(k)?.as_f64())
                .sum(),
        })
        .collect();
    let white_space = distinct.iter().filter(|n| n.white_space).count() as u32;
    let climbed: HashSet<Uuid> = above.keys().copied().chain([root]).collect();
    let inherited = inherited(db, org_id, root, &h, &climbed, (&at_cond, at)).await?;
    let around = around(db, org_id, root, &h, (&at_cond, at), &s, &hide).await?;
    let tallies = tallies(db, org_id, &h, &ids, (&at_cond, at), &s, hide).await?;
    Ok(HierarchyView {
        hierarchies,
        has_coverage: h.coverage.is_some(),
        key: h.key,
        nodes,
        truncated: cut,
        counts,
        totals,
        tallies,
        inherited,
        around,
        white_space,
    })
}

/// Every ancestor of `root` by the `up` steps, as parent → the children it was reached from.
async fn climb(
    db: &DatabaseConnection,
    org_id: i64,
    root: Uuid,
    up: &[HierarchyStep],
    at: &Condition,
) -> Result<Children> {
    let (parents, _) = expand(db, org_id, &[root], up, at).await?;
    let mut above: Children = HashMap::new();
    for (child, ps) in parents {
        for (p, link) in ps {
            // A parent that leads back to the opened object is a loop, not a level.
            if p != root {
                above.entry(p).or_default().push((child, link));
            }
        }
    }
    for of in above.values_mut() {
        of.sort_unstable();
    }
    Ok(above)
}

/// The links of the `inherited` types held by the opened object or an ancestor, each
/// object once: its own link first, then the first ancestor by name.
async fn inherited(
    db: &DatabaseConnection,
    org_id: i64,
    root: Uuid,
    h: &Hierarchy,
    climbed: &HashSet<Uuid>,
    (at, at_t): (&Condition, Option<DateTimeWithTimeZone>),
) -> Result<Vec<InheritedLink>> {
    if h.inherited.is_empty() {
        return Ok(Vec::new());
    }
    let edges = resource_edges::Entity::find()
        .filter(resource_edges::Column::OrgId.eq(org_id))
        .filter(resource_edges::Column::Relation.is_in(h.inherited.clone()))
        .filter(at.clone())
        .filter(resource_edges::Column::SourceObjectId.is_in(climbed.iter().copied()))
        .all(db)
        .await?;
    let pairs: Vec<(String, Uuid, Uuid)> = edges
        .into_iter()
        .filter_map(|e| Some((e.relation, e.source_object_id?, e.target_object_id?)))
        .collect();
    let rows = links::refs_at(db, org_id, pairs.iter().flat_map(|p| [p.1, p.2]), at_t).await?;
    let mut out: Vec<InheritedLink> = pairs
        .into_iter()
        .filter_map(|(link, by, to)| {
            Some(InheritedLink {
                link,
                object: links::object_ref(rows.get(&to)?),
                via: match by == root {
                    true => None,
                    false => Some(links::object_ref(rows.get(&by)?)),
                },
            })
        })
        .collect();
    let via = |i: &InheritedLink| i.via.as_ref().map(|v| v.title.clone());
    out.sort_by(|a, b| {
        (&a.link, &a.object.title, &a.object.id, via(a)).cmp(&(
            &b.link,
            &b.object.title,
            &b.object.id,
            via(b),
        ))
    });
    out.dedup_by(|b, a| a.link == b.link && a.object.id == b.object.id);
    Ok(out)
}

/// What the opened object itself is linked to, group by group; empty groups are left out.
async fn around(
    db: &DatabaseConnection,
    org_id: i64,
    root: Uuid,
    h: &Hierarchy,
    (at, at_t): (&Condition, Option<DateTimeWithTimeZone>),
    s: &super::OrgSchema,
    hide: &super::redact::Redaction,
) -> Result<Vec<AroundGroup>> {
    use resource_edges::Column::{SourceObjectId, TargetObjectId};
    let mut out = Vec::new();
    for a in &h.around {
        let Some(lt) = s.link_type(&a.link) else {
            continue;
        };
        let (near, far) = match a.inverse {
            false => (SourceObjectId, TargetObjectId),
            true => (TargetObjectId, SourceObjectId),
        };
        let mut here = Condition::any().add(near.eq(root));
        if lt.symmetric {
            here = here.add(far.eq(root));
        }
        let of_type = |cond: Condition| {
            resource_edges::Entity::find()
                .filter(resource_edges::Column::OrgId.eq(org_id))
                .filter(resource_edges::Column::Relation.eq(a.link.clone()))
                .filter(at.clone())
                .filter(cond)
                .order_by_desc(resource_edges::Column::ValidFrom)
                .order_by_desc(resource_edges::Column::Id)
        };
        let mut group = AroundGroup {
            link: a.link.clone(),
            name: a.name.clone(),
            names: a.names.clone(),
            side: a.side,
            by: a.by.clone(),
            ..Default::default()
        };
        if a.shared {
            let own = of_type(here).limit(SHARED_EDGES_MAX).all(db).await?;
            group.peers = peers(db, org_id, root, a, lt, own, of_type, at_t, hide).await?;
            group.total = group.peers.len() as u32;
            group.peers.truncate(AROUND_MAX);
        } else {
            group.total = of_type(here.clone()).count(db).await? as u32;
            let edges = of_type(here).limit(AROUND_MAX as u64).all(db).await?;
            group.links = links::views(db, org_id, &edges).await?;
        }
        if group.total > 0 {
            out.push(group);
        }
    }
    Ok(out)
}

/// The others linked to the objects `own` reaches, the one that shares the most first.
#[allow(clippy::too_many_arguments)]
async fn peers(
    db: &DatabaseConnection,
    org_id: i64,
    root: Uuid,
    a: &pnex_core::ontology::api::HierarchyAround,
    lt: &pnex_core::ontology::LinkTypeDef,
    own: Vec<resource_edges::Model>,
    of_type: impl Fn(Condition) -> sea_orm::Select<resource_edges::Entity>,
    at: Option<DateTimeWithTimeZone>,
    hide: &super::redact::Redaction,
) -> Result<Vec<SharedPeer>> {
    // A compared attribute the caller may not read leaves the counts alone (D443).
    let by = a.by.as_deref().filter(|k| {
        lt.attributes
            .iter()
            .any(|p| p.key == *k && !hide.hides(p.classification))
    });
    let value = |e: &resource_edges::Model| -> Option<String> {
        Some(e.attributes.get(by?)?.as_str()?.to_string())
    };
    // (this end, shared object) of an edge, whichever way it is read.
    let ends = |e: &resource_edges::Model| -> Vec<(Uuid, Uuid)> {
        let (Some(src), Some(tgt)) = (e.source_object_id, e.target_object_id) else {
            return Vec::new();
        };
        match (lt.symmetric, a.inverse) {
            (true, _) => vec![(src, tgt), (tgt, src)],
            (false, false) => vec![(src, tgt)],
            (false, true) => vec![(tgt, src)],
        }
    };
    let mine: HashMap<Uuid, Option<String>> = own
        .iter()
        .flat_map(|e| ends(e).into_iter().map(move |p| (p, value(e))))
        .filter(|((end, _), _)| *end == root)
        .map(|((_, shared), v)| (shared, v))
        .collect();
    if mine.is_empty() {
        return Ok(Vec::new());
    }
    let shared: Vec<Uuid> = mine.keys().copied().collect();
    let mut there = Condition::any();
    if lt.symmetric || !a.inverse {
        there = there.add(resource_edges::Column::TargetObjectId.is_in(shared.clone()));
    }
    if lt.symmetric || a.inverse {
        there = there.add(resource_edges::Column::SourceObjectId.is_in(shared));
    }
    let edges = of_type(there).limit(SHARED_EDGES_MAX).all(db).await?;
    let mut met: HashMap<Uuid, HashMap<Uuid, Option<String>>> = HashMap::new();
    for e in &edges {
        for (other, obj) in ends(e) {
            if other != root && mine.contains_key(&obj) {
                met.entry(other).or_default().insert(obj, value(e));
            }
        }
    }
    let rows = links::refs_at(db, org_id, met.keys().copied(), at).await?;
    let mut out: Vec<SharedPeer> = met
        .into_iter()
        .filter_map(|(other, objs)| {
            let mut outcomes: std::collections::BTreeMap<(String, String), u32> =
                Default::default();
            for (obj, theirs) in &objs {
                if let (Some(Some(own)), Some(theirs)) = (mine.get(obj), theirs) {
                    *outcomes.entry((own.clone(), theirs.clone())).or_default() += 1;
                }
            }
            Some(SharedPeer {
                object: links::object_ref(rows.get(&other)?),
                count: objs.len() as u32,
                outcomes: outcomes
                    .into_iter()
                    .map(|((own, other), count)| SharedOutcome { own, other, count })
                    .collect(),
            })
        })
        .collect();
    out.sort_by(|x, y| {
        (y.count, &x.object.title, &x.object.id).cmp(&(x.count, &y.object.title, &y.object.id))
    });
    Ok(out)
}

/// Nodes with an open link of a covering type (D330), at `at`.
async fn covered(
    db: &DatabaseConnection,
    org_id: i64,
    h: &Hierarchy,
    ids: &HashSet<Uuid>,
    at: &Condition,
) -> Result<HashSet<Uuid>> {
    let Some(c) = h.coverage.as_ref().filter(|c| !c.links.is_empty()) else {
        return Ok(HashSet::new());
    };
    let ids: Vec<Uuid> = ids.iter().copied().collect();
    let edges = resource_edges::Entity::find()
        .filter(resource_edges::Column::OrgId.eq(org_id))
        .filter(resource_edges::Column::Relation.is_in(c.links.clone()))
        .filter(at.clone())
        .filter(
            Condition::any()
                .add(resource_edges::Column::SourceObjectId.is_in(ids.clone()))
                .add(resource_edges::Column::TargetObjectId.is_in(ids)),
        )
        .all(db)
        .await?;
    Ok(edges
        .iter()
        .flat_map(|e| [e.source_object_id, e.target_object_id])
        .flatten()
        .collect())
}

/// What the nodes are linked to, counted (D330): each object at the other
/// end once, however many nodes it touches. A breakdown or filter on a
/// property the caller may not read would reveal it (D443): the breakdown
/// collapses into the whole count, the filtered count is left out.
async fn tallies(
    db: &DatabaseConnection,
    org_id: i64,
    h: &Hierarchy,
    ids: &HashSet<Uuid>,
    (at, at_t): (&Condition, Option<DateTimeWithTimeZone>),
    s: &super::OrgSchema,
    hide: super::redact::Redaction,
) -> Result<Vec<TallyCount>> {
    let mut out = Vec::new();
    let nodes: Vec<Uuid> = ids.iter().copied().collect();
    for t in &h.tallies {
        let Some(lt) = s.link_type(&t.link) else {
            continue;
        };
        let edges = resource_edges::Entity::find()
            .filter(resource_edges::Column::OrgId.eq(org_id))
            .filter(resource_edges::Column::Relation.eq(t.link.clone()))
            .filter(at.clone())
            .filter(
                Condition::any()
                    .add(resource_edges::Column::SourceObjectId.is_in(nodes.clone()))
                    .add(resource_edges::Column::TargetObjectId.is_in(nodes.clone())),
            )
            .all(db)
            .await?;
        let (mut others, mut from_source) = (HashSet::new(), false);
        for e in &edges {
            match (e.source_object_id, e.target_object_id) {
                (Some(a), Some(b)) if ids.contains(&a) && !ids.contains(&b) => {
                    from_source = true;
                    others.insert(b);
                }
                (Some(a), Some(b)) if ids.contains(&b) && !ids.contains(&a) => {
                    others.insert(a);
                }
                _ => {}
            }
        }
        let rows = links::refs_at(db, org_id, others, at_t).await?;
        let def_of = |r: &crate::models::_entities::objects::Model, key: &str| {
            s.object_type(&r.type_key)
                .and_then(|d| d.properties.iter().find(|p| p.key == key).cloned())
        };
        let hidden = |r: &crate::models::_entities::objects::Model, key: &str| {
            def_of(r, key).is_some_and(|p| hide.hides(p.classification))
        };
        if rows.values().any(|r| t.only.keys().any(|k| hidden(r, k))) {
            continue;
        }
        let kept: Vec<_> = rows
            .values()
            .filter(|r| {
                t.only.iter().all(|(k, vs)| {
                    r.properties
                        .get(k)
                        .and_then(|v| v.as_str())
                        .is_some_and(|v| vs.iter().any(|x| x == v))
                })
            })
            .collect();
        let (name, names) = if from_source {
            (lt.name.clone(), lt.names.clone())
        } else {
            (lt.inverse_name.clone(), lt.inverse_names.clone())
        };
        let by =
            t.by.as_deref()
                .filter(|k| !kept.iter().any(|r| hidden(r, k)));
        let mut counts: Vec<TallyCount> = Vec::new();
        for r in &kept {
            let value = by
                .and_then(|k| r.properties.get(k))
                .and_then(|v| v.as_str())
                .map(str::to_string);
            match counts.iter_mut().find(|c| c.value == value) {
                Some(c) => c.count += 1,
                None => counts.push(TallyCount {
                    link: t.link.clone(),
                    name: name.clone(),
                    names: names.clone(),
                    labels: value
                        .as_ref()
                        .zip(by)
                        .and_then(|(v, k)| def_of(r, k)?.labels.get(v).cloned())
                        .unwrap_or_default(),
                    value,
                    count: 1,
                }),
            }
        }
        // Stable order: a band that reshuffles at each read is unreadable.
        counts.sort_by(|a, b| a.value.cmp(&b.value));
        out.append(&mut counts);
    }
    Ok(out)
}

type Children = HashMap<Uuid, Vec<(Uuid, String)>>;

/// Children of every node within `DEPTH_MAX` levels, one query per level,
/// in the order of the steps. `true` when the node cap stopped the walk.
async fn expand(
    db: &DatabaseConnection,
    org_id: i64,
    roots: &[Uuid],
    steps: &[HierarchyStep],
    at: &Condition,
) -> Result<(Children, bool)> {
    let relations: Vec<String> = steps.iter().map(|s| s.link.clone()).collect();
    let mut children: Children = HashMap::new();
    let mut seen: HashSet<Uuid> = roots.iter().copied().collect();
    let mut frontier = roots.to_vec();
    for _ in 0..DEPTH_MAX {
        if frontier.is_empty() || steps.is_empty() {
            break;
        }
        let edges = resource_edges::Entity::find()
            .filter(resource_edges::Column::OrgId.eq(org_id))
            .filter(resource_edges::Column::Relation.is_in(relations.clone()))
            .filter(at.clone())
            .filter(
                Condition::any()
                    .add(resource_edges::Column::SourceObjectId.is_in(frontier.clone()))
                    .add(resource_edges::Column::TargetObjectId.is_in(frontier.clone())),
            )
            .all(db)
            .await?;
        let mut next = Vec::new();
        for node in &frontier {
            let mut out = Vec::new();
            for step in steps {
                for e in edges.iter().filter(|e| e.relation == step.link) {
                    let (from, to) = match step.inverse {
                        false => (e.source_object_id, e.target_object_id),
                        true => (e.target_object_id, e.source_object_id),
                    };
                    if let (Some(f), Some(t)) = (from, to) {
                        if f == *node && !out.iter().any(|(c, _)| *c == t) {
                            out.push((t, step.link.clone()));
                        }
                    }
                }
            }
            for (c, _) in &out {
                if seen.insert(*c) {
                    next.push(*c);
                }
            }
            if !out.is_empty() {
                children.insert(*node, out);
            }
            if seen.len() > NODES_MAX {
                return Ok((children, true));
            }
        }
        frontier = next;
    }
    Ok((children, false))
}
