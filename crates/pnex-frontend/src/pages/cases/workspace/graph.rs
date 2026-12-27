//! The case graph (cases.md K31): events (diamonds) and the
//! objects they involve (circles), an edge per attachment with its role,
//! the ontology relations among members dashed (faded before they start,
//! hidden once closed at the cursor). A deterministic force layout (`pnex_core::ontology::layout`,
//! seeded by the case id) places the nodes once; a newcomer never moves the
//! others, and a node dragged by hand stays where it is dropped — saved
//! for the whole team ("Re-layout" clears it). What lies
//! after the cursor fades (only classes change per frame). Double-click an
//! object to expand it: its neighbours counted by link and type, then the
//! ones picked, until "Undo expansion" or "Keep" (they join the undated).
//! Drawn by Sigma.js when the browser can (cases.md, bridge in
//! `graph_viewer.rs`), by the SVG below otherwise.

use pnex_core::ontology::roles as r;
use std::collections::{HashMap, HashSet};

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::ontology::api::{
    CaseAttachInput, CaseWorkspace, ExpandFacet, ExpandInput, ExpandResult, LinkView, ObjectRef,
};
use pnex_core::ontology::layout::{force_layout, LayoutNode};
use pnex_core::ontology::REL_IN_CASE;
use pnex_core::outposts::OutpostActionView;

use serde_json::{json, Value};

use super::{model, Sel, Ws};
use crate::api;
use crate::app::Route;
use crate::components::ontology::add_to_case::role_label;
use crate::components::ontology::type_label_of;
use crate::components::ui::{BTN_GHOST, BTN_PRIMARY_SM, BTN_SECONDARY_SM};
use crate::graph_viewer;
use crate::state::toasts;

/// Nodes drawn at most by the SVG fallback; the rest is counted.
const CAP: usize = 300;
/// Nodes drawn at most by Sigma (WebGL): a parliament fits, Barnes-Hut lays
/// it out (graph_layout.js), the server keeps as many positions (layout.rs).
const SIGMA_CAP: usize = 2_000;
/// Under this many nodes every label shows; above, on hover or selection.
const LABELS_UNDER: usize = 40;
const SVG_ID: &str = "cw-graph";
const GRAPH_HOST: &str = "cw-graph-sigma";
const SIGNAL: &str = "var(--color-signal, #1f6f8b)";
const SIGNAL_SOFT: &str = "var(--color-signal-soft, #e3f0f4)";

#[derive(Debug, Clone, PartialEq)]
pub(super) struct GNode {
    pub id: String,
    pub title: String,
    pub event_from: Option<i64>,
    /// Added by an expansion, not (yet) in the case.
    pub extra: bool,
    /// `event`, or the colour family of the object's type (`family`).
    pub family: &'static str,
    /// The object's type key (`event` for an event): the cluster view's group.
    pub type_key: String,
    /// Pieces and claims folded into this node (cases.md K49).
    pub evidence: usize,
}

/// Colour family of an object type in the graph (cases.md GS6), from the role
/// of the type (D441); a family is named by its role word.
pub(super) fn family(type_key: &str) -> &'static str {
    let is = |role| crate::state::roles::is(type_key, role);
    if is(r::PERSON) {
        r::PERSON
    // An outlet or a party is an organization for the reader (media_coverage).
    } else if is(r::ORGANIZATION) || is(r::PARTY) || type_key == "media" {
        r::ORGANIZATION
    } else if is(r::PLACE) {
        r::PLACE
    } else if is(r::PIECE) {
        r::PIECE
    } else if is(r::CLAIM) || is(r::HYPOTHESIS) || is(r::STATEMENT) {
        r::CLAIM
    } else if [
        r::IDENTIFIER,
        r::IDENTITY_DOCUMENT,
        r::BORNE_NAME,
        r::VEHICLE,
    ]
    .into_iter()
    .any(is)
    {
        r::IDENTIFIER
    } else {
        "other"
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(super) enum EdgeKind {
    /// An attachment: the role, the event's start.
    Role { role: String, at: Option<i64> },
    /// An ontology relation and its validity.
    Relation {
        link_type: String,
        from: Option<i64>,
        to: Option<i64>,
        /// Computed at read through another object (D1451): dotted, valid at every instant.
        composed: bool,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct GEdge {
    pub a: usize,
    pub b: usize,
    pub kind: EdgeKind,
}

/// Nodes and edges of the graph, and how many nodes the cap left out.
pub(super) fn build(
    w: &CaseWorkspace,
    follow: Option<&str>,
    relations: &[LinkView],
    extra: &[ExpandResult],
    cap: usize,
) -> (Vec<GNode>, Vec<GEdge>, usize) {
    let mut nodes: Vec<GNode> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    let mut hidden = 0;
    let mut add =
        |nodes: &mut Vec<GNode>, o: &ObjectRef, at: Option<i64>, extra: bool, event: bool| {
            if let Some(i) = index.get(&o.id) {
                return Some(*i);
            }
            if nodes.len() == cap {
                hidden += 1;
                return None;
            }
            index.insert(o.id.clone(), nodes.len());
            nodes.push(GNode {
                id: o.id.clone(),
                title: o.title.clone(),
                event_from: at,
                extra,
                family: if event { "event" } else { family(&o.type_key) },
                type_key: if event {
                    "event".into()
                } else {
                    o.type_key.clone()
                },
                evidence: 0,
            });
            Some(nodes.len() - 1)
        };
    let mut edges = Vec::new();
    let events = w
        .events
        .iter()
        .filter(|e| follow.is_none_or(|f| e.attachments.iter().any(|a| a.object.id == f)));
    for e in events {
        let at = model::span(&e.event).map(|s| s.0);
        let ev = ObjectRef {
            id: e.event.id.clone(),
            type_key: e.event.type_key.clone(),
            title: e.event.title.clone(),
            native_id: e.event.native_id.clone(),
        };
        let Some(ei) = add(&mut nodes, &ev, at, false, true) else {
            continue;
        };
        for a in &e.attachments {
            if let Some(oi) = add(&mut nodes, &a.object, None, false, false) {
                edges.push(GEdge {
                    a: ei,
                    b: oi,
                    kind: EdgeKind::Role {
                        role: a.role.clone(),
                        at,
                    },
                });
            }
        }
    }
    if follow.is_none() {
        for u in &w.undated {
            add(&mut nodes, u, None, false, false);
        }
    }
    for x in extra {
        for n in &x.nodes {
            add(&mut nodes, n, None, true, false);
        }
    }
    // Sub-cases (GS16): a node each, tied below to the members they share.
    let subs: Vec<(usize, &Vec<String>)> = if follow.is_none() {
        w.children
            .iter()
            .filter_map(|c| Some((add(&mut nodes, &c.case, None, false, false)?, &c.shared)))
            .collect()
    } else {
        Vec::new()
    };
    for (ci, shared) in subs {
        for oi in shared.iter().filter_map(|id| index.get(id)) {
            edges.push(GEdge {
                a: ci,
                b: *oi,
                kind: EdgeKind::Relation {
                    link_type: REL_IN_CASE.into(),
                    from: None,
                    to: None,
                    composed: false,
                },
            });
        }
    }
    let ms = |s: &str| model::ms(s);
    for l in relations
        .iter()
        .chain(extra.iter().flat_map(|x| x.links.iter()))
    {
        let (Some(a), Some(b)) = (index.get(&l.source.id), index.get(&l.target.id)) else {
            continue;
        };
        edges.push(GEdge {
            a: *a,
            b: *b,
            kind: EdgeKind::Relation {
                link_type: l.link_type.clone(),
                from: (!l.composed).then(|| ms(&l.valid_from)).flatten(),
                to: l.valid_to.as_deref().and_then(ms),
                composed: l.composed,
            },
        });
    }
    (nodes, edges, hidden)
}

/// Marks the nodes that stand for what a read looked at: no object of the ontology.
const SEEN: &str = "seen:";

fn seen_id(read: &OutpostActionView, thing: Option<&str>) -> String {
    match thing {
        Some(id) => format!("{SEEN}{}/{id}", read.environment),
        None => format!("{SEEN}{}", read.environment),
    }
}

/// Adds what the reads of the case looked at (it-operations.md D1490): a tree per
/// environment, whatever the source. Drawn from the reads, nothing is written to the
/// ontology. Left out while one object is followed.
pub(super) fn with_reads(
    (mut nodes, mut edges, hidden): (Vec<GNode>, Vec<GEdge>, usize),
    reads: &[OutpostActionView],
    follow: Option<&str>,
) -> (Vec<GNode>, Vec<GEdge>, usize) {
    if follow.is_some() {
        return (nodes, edges, hidden);
    }
    let mut index: HashMap<String, usize> = HashMap::new();
    let mut add = |id: String, title: &str, kind: &str| {
        *index.entry(id).or_insert_with_key(|id| {
            nodes.push(GNode {
                id: id.clone(),
                title: title.into(),
                event_from: None,
                extra: false,
                family: "other",
                type_key: kind.into(),
                evidence: 0,
            });
            nodes.len() - 1
        })
    };
    // What holds each node: one read may know less than another (an event names its pod,
    // not the deployment).
    let mut holders: std::collections::BTreeMap<usize, std::collections::BTreeSet<usize>> =
        Default::default();
    for r in reads.iter().filter(|r| !r.things.is_empty()) {
        add(seen_id(r, None), &r.environment, "environment");
        for t in &r.things {
            let node = add(seen_id(r, Some(&t.id)), &t.name, &t.kind);
            // Already there: a thing is told after what holds it, the server checks it.
            let holder = add(seen_id(r, t.inside.as_deref()), "", "");
            holders.entry(node).or_default().insert(holder);
        }
    }
    for (node, all) in &holders {
        let nearer = |far: &usize| {
            let holds = |h: &usize| holders.get(h).is_some_and(|up| up.contains(far));
            all.iter().any(|h| h != far && holds(h))
        };
        for holder in all.iter().filter(|h| !nearer(h)) {
            edges.push(GEdge {
                a: *holder,
                b: *node,
                kind: EdgeKind::Relation {
                    link_type: String::new(),
                    from: None,
                    to: None,
                    composed: false,
                },
            });
        }
    }
    (nodes, edges, hidden)
}

/// A legend chip for one type of the family « other »: its icon in its colour, its name and
/// count; a click hides or shows its objects (D1511).
#[component]
fn TypeChip(
    type_key: String,
    name: String,
    count: usize,
    families: Signal<HashSet<String>>,
) -> Element {
    let chip = type_chip(&type_key);
    let off = families.read().contains(&chip);
    let tint = crate::state::roles::color(&type_key).unwrap_or_else(|| "idle".into());
    let icon = crate::state::roles::icon(&type_key);
    rsx! {
        button {
            r#type: "button",
            class: "inline-flex items-center gap-1 rounded-full border px-2 py-0.5 text-xs",
            class:
            if off {
                "border-line text-slate line-through"
            } else {
                "border-line-strong text-ink"
            },
            "aria-pressed": !off,
            "data-testid": "cw-type-{type_key}",
            onclick: move |_| {
                families
                    .with_mut(|h| {
                        if !h.remove(&chip) {
                            h.insert(chip.clone());
                        }
                    });
            },
            span { style: "color: var(--color-{tint})",
                crate::components::ontology::TypeIcon { icon, class: "h-3 w-3" }
            }
            {t!("cw-graph-type", name : name, count : count)}
        }
    }
}

/// The latest read that looked at a node; `reads` come the latest first.
pub(super) fn read_of(reads: &[OutpostActionView], node: &str) -> Option<String> {
    let looked = |r: &&OutpostActionView| {
        !r.things.is_empty()
            && (seen_id(r, None) == node
                || r.things.iter().any(|t| seen_id(r, Some(&t.id)) == node))
    };
    reads.iter().find(looked).map(|r| r.id.clone())
}

/// Families the graph can hide; `piece` and `claim` go together as the
/// evidence layer, hidden by default (K49).
pub(super) const FAMILIES: [&str; 7] = [
    r::PERSON,
    r::ORGANIZATION,
    // Hideable like the others: thousands of imported contracts can fill
    // the whole graph.
    "event",
    r::PLACE,
    r::IDENTIFIER,
    "other",
    EVIDENCE,
];
pub(super) const EVIDENCE: &str = "evidence";

/// Colour token of a family chip: the same as its nodes in graph.js.
fn family_token(family: &str) -> &'static str {
    match family {
        r::PERSON => "signal",
        r::ORGANIZATION => "ok",
        r::PLACE | r::IDENTIFIER => "warn",
        EVIDENCE => "mark",
        "event" => "ink",
        _ => "idle",
    }
}

/// The legend chip of one type of the family « other » (cases.md D1511).
pub(super) fn type_chip(type_key: &str) -> String {
    format!("type:{type_key}")
}

fn is_evidence(family: &str) -> bool {
    matches!(family, r::PIECE | r::CLAIM)
}

/// The graph without the hidden families. A hidden piece or claim is not
/// lost: every node it touched counts it in `evidence` (a badge).
pub(super) fn without(
    (nodes, edges, capped): (Vec<GNode>, Vec<GEdge>, usize),
    hidden: &HashSet<String>,
) -> (Vec<GNode>, Vec<GEdge>, usize) {
    let gone = |n: &GNode| {
        hidden.contains(n.family)
            || (is_evidence(n.family) && hidden.contains(EVIDENCE))
            || hidden.contains(&type_chip(&n.type_key))
    };
    let mut evidence = vec![0usize; nodes.len()];
    for e in &edges {
        for (x, y) in [(e.a, e.b), (e.b, e.a)] {
            if is_evidence(nodes[x].family) && gone(&nodes[x]) && !gone(&nodes[y]) {
                evidence[y] += 1;
            }
        }
    }
    let mut map = vec![None; nodes.len()];
    let mut kept = Vec::new();
    for (i, n) in nodes.into_iter().enumerate() {
        if !gone(&n) {
            map[i] = Some(kept.len());
            kept.push(GNode {
                evidence: evidence[i],
                ..n
            });
        }
    }
    let edges = edges
        .into_iter()
        .filter_map(|e| {
            Some(GEdge {
                a: map[e.a]?,
                b: map[e.b]?,
                kind: e.kind,
            })
        })
        .collect();
    (kept, edges, capped)
}

/// At most `cap` nodes of a graph, after the family filter: hiding a
/// family makes room for the nodes the cap left out. Nodes touched by an
/// edge go first, so a big case keeps its links instead of a cloud of
/// loose members; order is otherwise kept.
pub(super) fn cut(
    (nodes, edges, capped): (Vec<GNode>, Vec<GEdge>, usize),
    cap: usize,
) -> (Vec<GNode>, Vec<GEdge>, usize) {
    if nodes.len() <= cap {
        return (nodes, edges, capped);
    }
    let dropped = nodes.len() - cap;
    let mut linked = vec![false; nodes.len()];
    for e in &edges {
        linked[e.a] = true;
        linked[e.b] = true;
    }
    let mut keep = vec![false; nodes.len()];
    let order = (0..nodes.len())
        .filter(|i| linked[*i])
        .chain((0..nodes.len()).filter(|i| !linked[*i]));
    for i in order.take(cap) {
        keep[i] = true;
    }
    let mut map = vec![None; nodes.len()];
    let mut kept = Vec::with_capacity(cap);
    for (i, n) in nodes.into_iter().enumerate() {
        if keep[i] {
            map[i] = Some(kept.len());
            kept.push(n);
        }
    }
    let edges = edges
        .into_iter()
        .filter_map(|e| {
            Some(GEdge {
                a: map[e.a]?,
                b: map[e.b]?,
                kind: e.kind,
            })
        })
        .collect();
    (kept, edges, capped + dropped)
}

/// How a relation draws at the cursor: valid then; not yet (faded: it is
/// often recorded after the facts); closed before (hidden).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Shown {
    Live,
    Ahead,
    Gone,
}

pub(super) fn relation_at(from: Option<i64>, to: Option<i64>, cursor: i64) -> Shown {
    if to.is_some_and(|t| t <= cursor) {
        Shown::Gone
    } else if from.is_some_and(|f| f > cursor) {
        Shown::Ahead
    } else {
        Shown::Live
    }
}

/// Nodes not there yet: an event after the cursor; an object whose every tie (to an
/// event, or a relation) starts after it. Without a tie, a piece has no date: always there.
pub(super) fn faded(nodes: &[GNode], edges: &[GEdge], cursor: i64) -> Vec<bool> {
    let mut out: Vec<bool> = nodes
        .iter()
        .map(|n| n.event_from.is_some_and(|t| t > cursor))
        .collect();
    let mut past: HashSet<usize> = HashSet::new();
    let mut attached: HashSet<usize> = HashSet::new();
    for e in edges {
        let (a, from) = match e.kind {
            EdgeKind::Role { at, .. } => (None, at),
            EdgeKind::Relation { from, .. } => (Some(e.a), from),
        };
        for i in a.into_iter().chain([e.b]) {
            if nodes[i].family == "event" {
                continue;
            }
            attached.insert(i);
            if from.is_none_or(|t| t <= cursor) {
                past.insert(i);
            }
        }
    }
    for i in attached.difference(&past) {
        out[*i] = true;
    }
    out
}

/// Main images drawn at most in one graph (D1511): each is downloaded whole.
const PICTURES_SHOWN: usize = 200;

/// What graph.js draws (cases.md GS3): nodes with their saved
/// or held position if any, edges by node id.
pub(super) fn sigma_data(
    nodes: &[GNode],
    edges: &[GEdge],
    pos: &HashMap<String, (f64, f64)>,
    aspect: f64,
    pictures: &HashMap<String, String>,
) -> Value {
    // The drawing of each type's icon once, and its colour on each node (D1511); the role
    // cache is read once per type.
    let mut icons = serde_json::Map::new();
    let mut tints: HashMap<&str, Option<String>> = HashMap::new();
    let nodes: Vec<Value> = nodes
        .iter()
        .map(|n| {
            let event = n.family == "event";
            let mut v = json!({
                "id": n.id, "title": n.title, "family": n.family, "type": n.type_key,
                "event": event, "at": n.event_from, "extra": n.extra,
                "evidence": n.evidence,
            });
            if !event {
                let tint = tints
                    .entry(n.type_key.as_str())
                    .or_insert_with(|| crate::state::roles::color(&n.type_key));
                v["tint"] = json!(tint);
                icons.entry(n.type_key.clone()).or_insert_with(|| {
                    json!(crate::components::ontology::icon_paths(
                        &crate::state::roles::icon(&n.type_key)
                    ))
                });
            }
            if let Some((x, y)) = pos.get(&n.id) {
                v["x"] = json!(x);
                v["y"] = json!(y);
            }
            if let Some(url) = pictures.get(&n.id) {
                v["picture"] = json!(url);
            }
            v
        })
        .collect();
    let edges: Vec<Value> = edges
        .iter()
        .map(|e| {
            let (kind, label, link, composed) = match &e.kind {
                EdgeKind::Role { role, .. } => ("role", role_label(role), None, false),
                EdgeKind::Relation { link_type, composed, .. } => {
                    ("relation", link_type.replace('_', " "), Some(link_type), *composed)
                }
            };
            json!({ "a": nodes[e.a]["id"], "b": nodes[e.b]["id"], "kind": kind, "label": label, "link": link, "composed": composed })
        })
        .collect();
    json!({ "nodes": nodes, "edges": edges, "aspect": aspect, "icons": icons })
}

/// The cursor's effect, computed here and applied as is by graph.js (GS8):
/// node ids not there yet (faded, or left out in history), relations not live (by edge
/// key `e<index>`).
pub(super) fn sigma_state(
    nodes: &[GNode],
    edges: &[GEdge],
    cursor: i64,
    history: bool,
    selected: Option<&str>,
) -> Value {
    let fade = faded(nodes, edges, cursor);
    let faded_ids: Vec<&str> = nodes
        .iter()
        .zip(&fade)
        .filter(|(_, f)| **f)
        .map(|(n, _)| n.id.as_str())
        .collect();
    let mut shown = serde_json::Map::new();
    for (k, e) in edges.iter().enumerate() {
        if let EdgeKind::Relation { from, to, .. } = e.kind {
            match relation_at(from, to, cursor) {
                Shown::Gone => shown.insert(format!("e{k}"), json!("gone")),
                Shown::Ahead if history => shown.insert(format!("e{k}"), json!("gone")),
                Shown::Ahead => shown.insert(format!("e{k}"), json!("ahead")),
                Shown::Live => None,
            };
        }
    }
    let (faded_ids, later) = if history {
        (Vec::new(), faded_ids)
    } else {
        (faded_ids, Vec::new())
    };
    json!({
        "selected": selected, "faded": faded_ids, "later": later, "edges": shown, "mode": "force",
    })
}

/// Layout coordinates onto the panel's pixels: one scale for both axes
/// (never enlarging more than 1.5 ×), centred; nodes and labels keep their
/// size on screen whatever the layout's extent.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Fit {
    k: f64,
    ox: f64,
    oy: f64,
    x0: f64,
    y0: f64,
    pub w: f64,
    pub h: f64,
}

impl Fit {
    pub fn new(points: &[(f64, f64)], w: f64, h: f64) -> Self {
        // Room for the labels and, top left, the "+" and the tools.
        let pad = 72.0;
        let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
        for (x, y) in points {
            x0 = x0.min(*x);
            y0 = y0.min(*y);
            x1 = x1.max(*x);
            y1 = y1.max(*y);
        }
        if points.is_empty() {
            (x0, y0, x1, y1) = (0.0, 0.0, 1.0, 1.0);
        }
        let (rx, ry) = ((x1 - x0).max(1.0), (y1 - y0).max(1.0));
        let k = ((w - 2.0 * pad) / rx)
            .min((h - 2.0 * pad) / ry)
            .clamp(1e-3, 1.5);
        Self {
            k,
            ox: (w - rx * k) / 2.0,
            oy: (h - ry * k) / 2.0,
            x0,
            y0,
            w,
            h,
        }
    }

    /// The same fit seen through a zoom (around the panel's centre) and a
    /// pan, both in screen pixels.
    pub fn view(mut self, zoom: f64, pan: (f64, f64)) -> Self {
        let (cx, cy) = (self.w / 2.0, self.h / 2.0);
        self.ox = cx + (self.ox - cx) * zoom + pan.0;
        self.oy = cy + (self.oy - cy) * zoom + pan.1;
        self.k *= zoom;
        self
    }

    pub fn px(&self, (x, y): (f64, f64)) -> (f64, f64) {
        (
            self.ox + (x - self.x0) * self.k,
            self.oy + (y - self.y0) * self.k,
        )
    }

    pub fn layout_of(&self, (px, py): (f64, f64)) -> (f64, f64) {
        (
            self.x0 + (px - self.ox) / self.k,
            self.y0 + (py - self.oy) / self.k,
        )
    }
}

/// Neighbours offered by an expansion: the node, the facets, the ticked ones.
#[derive(Clone, PartialEq)]
struct Offer {
    node: String,
    title: String,
    facets: Vec<ExpandFacet>,
    ticked: HashSet<usize>,
}

#[component]
pub(super) fn Graph(workspace: CaseWorkspace) -> Element {
    let ws = use_context::<Ws>();
    let mut positions = use_signal(HashMap::<String, (f64, f64)>::new);
    let mut extra = use_signal(Vec::<ExpandResult>::new);
    // Hidden families; the evidence layer starts folded into badges (K49).
    let mut families = use_signal(|| HashSet::from([EVIDENCE.to_string()]));
    let mut relayout = use_signal(|| 0u32);
    let mut drag = use_signal(|| None::<(String, bool)>);
    // View: zoom around the pointer (wheel), pan by dragging the background.
    let mut zoom = use_signal(|| 1.0f64);
    let mut pan = use_signal(|| (0.0f64, 0.0f64));
    let mut panning = use_signal(|| None::<((f64, f64), (f64, f64))>);
    // The fit stays put from a drag on (no rescale under the hand, a dropped
    // node stays where it was let go) until nodes come or go, or re-layout.
    let mut held = use_signal(|| None::<Fit>);
    // The panel's size, followed (the timeline folds and unfolds under it):
    // the drawing refits instead of stretching.
    let mut size = use_signal(|| (0.0f64, 0.0f64));
    use_effect(move || {
        spawn(async move {
            let mut ev = document::eval(
                r#"
                const el = document.getElementById('cw-graph-box');
                if (el) {
                    new ResizeObserver((es) => {
                        const r = es[0].contentRect;
                        dioxus.send([r.width, r.height]);
                    }).observe(el);
                }
                await new Promise(() => {});
                "#,
            );
            while let Ok(wh) = ev.recv::<(f64, f64)>().await {
                held.set(None);
                size.set(wh);
            }
        });
    });
    let mut hover = use_signal(|| None::<String>);
    let mut offer = use_signal(|| None::<Offer>);
    let relations = use_resource(move || {
        let _ = (ws.data)();
        let id = ws.case_id.peek().clone();
        async move { api::cases::relations(&id).await.unwrap_or_default() }
    });
    // The main image of the objects drawn (D1511), as blob URLs; one the reader may not
    // see, or that does not load, leaves the type's icon.
    let mut shown_urls = use_signal(Vec::<String>::new);
    let pictures = use_resource(move || {
        let rel = relations.read().clone().unwrap_or_default();
        let follow = (ws.follow)();
        let ids: Vec<String> = (ws.data)()
            .map(|w| {
                let (nodes, _, _) = build(&w, follow.as_deref(), &rel, &extra(), usize::MAX);
                nodes
                    .into_iter()
                    .filter(|n| n.family != "event")
                    .map(|n| n.id)
                    .collect()
            })
            .unwrap_or_default();
        async move {
            let mut out: HashMap<String, String> = HashMap::new();
            if ids.is_empty() {
                return out;
            }
            let found = api::ontology::pictures(&ids).await.unwrap_or_default();
            // shortcut: the whole media is downloaded (no thumbnail route), so at most
            // PICTURES_SHOWN per graph; a thumbnail route would lift the cap.
            for p in found.into_iter().take(PICTURES_SHOWN) {
                let path = api::media::content_path(&p.media_id);
                if let Some(url) = crate::util::media_blob_url(&path, None).await {
                    out.insert(p.object_id, url);
                }
            }
            // The previous blob URLs are not drawn any more: release them.
            for url in shown_urls.replace(out.values().cloned().collect()) {
                crate::util::release_image_url(&url);
            }
            out
        }
    });
    use_drop(move || {
        for url in shown_urls.peek().iter() {
            crate::util::release_image_url(url);
        }
    });
    let mut seeded = use_signal(|| false);
    // Sigma renderer: None while it mounts, then whether it took (else SVG).
    let mut sigma = use_signal(|| None::<bool>);
    // Sigma view: `force`, `clusters` (a disc per type) or `hierarchy`
    // (relations point down, owner above owned).
    let mut view = use_signal(|| "force");
    // Nodes clicked in turn: the last one is the orbit's centre; empty =
    // the view above. "Back" walks it back.
    let mut orbit = use_signal(Vec::<String>::new);
    let navigator = use_navigator();
    let types = use_resource(|| async { api::ontology::types().await.unwrap_or_default() });
    let cap = move || {
        if *sigma.peek() == Some(true) {
            SIGMA_CAP
        } else {
            CAP
        }
    };
    use_effect(move || {
        let opts = json!({
            "caseId": ws.case_id.peek().clone(),
            "canWrite": ws.can_write,
            "canDrag": true,
            "busyLabel": t!("cw-graph-laying-out").to_string(),
        });
        spawn(async move {
            let ok = graph_viewer::mount(GRAPH_HOST, &opts).await;
            sigma.set(Some(ok));
        });
    });
    use_drop(|| graph_viewer::unmount(GRAPH_HOST));
    // Place the newcomers; whatever has a position keeps it.
    use_effect(move || {
        let _ = relayout();
        let svg = sigma() == Some(false);
        let Some(w) = (ws.data)() else { return };
        // The arrangement the team saved, applied once before the first layout.
        let Some(saved) = (ws.layout)() else {
            return;
        };
        let rel = relations.read().clone().unwrap_or_default();
        let (nodes, edges, _) = cut(
            without(
                with_reads(
                    build(&w, (ws.follow)().as_deref(), &rel, &extra(), usize::MAX),
                    &ws.reads.read(),
                    (ws.follow)().as_deref(),
                ),
                &families.read(),
            ),
            cap(),
        );
        let mut prev = positions.peek().clone();
        if !*seeded.peek() {
            prev.extend(saved.positions);
            seeded.set(true);
            if !svg {
                positions.set(prev);
                return;
            }
        }
        // Sigma lays out in JS.
        if !svg {
            return;
        }
        let input: Vec<LayoutNode> = nodes
            .iter()
            .map(|n| LayoutNode {
                key: n.id.clone(),
                fixed: prev.get(&n.id).copied(),
            })
            .collect();
        let pairs: Vec<(usize, usize)> = edges.iter().map(|e| (e.a, e.b)).collect();
        // The frame takes the panel's shape: a wide panel, a wide drawing.
        let aspect = crate::util::element_rect(SVG_ID).map_or(1.6, |r| r.2 / r.3.max(1.0));
        let placed = force_layout(&input, &pairs, &ws.case_id.peek(), aspect);
        // A newcomer may need room: only then does the drawing re-fit.
        if nodes.iter().any(|n| !prev.contains_key(&n.id)) {
            held.set(None);
        }
        let mut next = prev;
        for (n, p) in nodes.iter().zip(placed) {
            next.insert(n.id.clone(), p);
        }
        positions.set(next);
    });
    // Saves the arrangement (none = back to the automatic layout).
    let save = move |p: HashMap<String, (f64, f64)>| {
        // What a read looked at has no object id to keep a place under.
        let kept = p.into_iter().filter(|(id, _)| !id.starts_with(SEEN));
        ws.save_layout(|l| l.positions = kept.collect());
    };
    // Neighbours of `node` not shown yet, offered for an expansion.
    let open_offer = move |node: String, title: String, mut shown: Vec<String>| {
        if node.starts_with(SEEN) {
            return;
        }
        shown.retain(|id| !id.starts_with(SEEN));
        let id = ws.case_id.peek().clone();
        let input = ExpandInput {
            object_id: node.clone(),
            exclude: shown,
            pick: None,
        };
        spawn(async move {
            match api::cases::expand(&id, &input).await {
                Ok(r) if r.facets.is_empty() => toasts::info(t!("cw-expand-none").to_string()),
                Ok(r) => offer.set(Some(Offer {
                    node,
                    title,
                    facets: r.facets,
                    ticked: HashSet::new(),
                })),
                Err(e) => toasts::error(e),
            }
        });
    };
    // Sigma: the data when it changes, then the cursor's state.
    let mut sent = use_signal(String::new);
    use_effect(move || {
        if sigma() != Some(true) || !seeded() {
            return;
        }
        let Some(w) = (ws.data)() else { return };
        let rel = relations.read().clone().unwrap_or_default();
        let (nodes, edges, _) = cut(
            without(
                with_reads(
                    build(&w, (ws.follow)().as_deref(), &rel, &extra(), usize::MAX),
                    &ws.reads.read(),
                    (ws.follow)().as_deref(),
                ),
                &families.read(),
            ),
            cap(),
        );
        let aspect = crate::util::element_rect(GRAPH_HOST).map_or(1.6, |r| r.2 / r.3.max(1.0));
        let data = sigma_data(
            &nodes,
            &edges,
            &positions.peek(),
            aspect,
            &pictures.read().clone().unwrap_or_default(),
        );
        let selected = match (ws.sel)() {
            Sel::Event(id) | Sel::Object(id) => Some(id),
            Sel::None => None,
        };
        let mut state = sigma_state(&nodes, &edges, ws.at(), (ws.history)(), selected.as_deref());
        let trail = orbit();
        state["mode"] = json!(if trail.is_empty() { view() } else { "orbit" });
        state["center"] = json!(trail.last());
        let types = types.read().clone().unwrap_or_default();
        let names: serde_json::Map<String, Value> = nodes
            .iter()
            .map(|n| {
                (
                    n.type_key.clone(),
                    json!(type_label_of(&types, &n.type_key)),
                )
            })
            .collect();
        state["clusterNames"] = Value::Object(names);
        let path = (ws.path)();
        if !path.is_empty() {
            // Off the path: faded like what lies after the cursor.
            let on: HashSet<&str> = path.iter().map(|o| o.id.as_str()).collect();
            state["faded"] = json!(nodes
                .iter()
                .filter(|n| !on.contains(n.id.as_str()))
                .map(|n| n.id.as_str())
                .collect::<Vec<_>>());
        }
        spawn(async move {
            // The aspect alone does not make new data.
            let key = data["nodes"].to_string() + &data["edges"].to_string();
            if *sent.peek() != key && graph_viewer::send(GRAPH_HOST, "setData", &data).await {
                sent.set(key);
            }
            graph_viewer::send(GRAPH_HOST, "setState", &state).await;
        });
    });
    // Gestures on the Sigma canvas, polled.
    use_future(move || async move {
        // An event left by an earlier mount is not ours.
        let mut seen = graph_viewer::take_event(GRAPH_HOST, 0)
            .await
            .map_or(0, |e| e.seq);
        loop {
            crate::util::sleep(std::time::Duration::from_millis(150)).await;
            if *sigma.peek() != Some(true) {
                continue;
            }
            let Some(ev) = graph_viewer::take_event(GRAPH_HOST, seen).await else {
                continue;
            };
            seen = ev.seq;
            let Some(w) = ws.data.peek().clone() else {
                continue;
            };
            let is_event = |id: &str| w.events.iter().any(|e| e.event.id == id);
            let mut sel = ws.sel;
            if let ("click", Some(id)) = (ev.kind.as_str(), &ev.id) {
                // A click brings the node to the centre of its orbit.
                orbit.with_mut(|t| {
                    if t.last() != Some(id) {
                        t.push(id.clone());
                    }
                });
            }
            match (ev.kind.as_str(), ev.id) {
                ("click", Some(id)) if is_event(&id) => ws.pick_event(id),
                ("click", Some(id)) if id.starts_with(SEEN) => {
                    let read = read_of(&ws.reads.peek(), &id);
                    let mut open = ws.read_open;
                    open.set(read);
                }
                ("click", Some(id)) => sel.set(Sel::Object(id)),
                ("stage", _) => sel.set(Sel::None),
                ("dblclick", Some(id)) if w.children.iter().any(|c| c.case.id == id) => {
                    navigator.push(Route::CaseWorkspace { id });
                }
                ("dblclick", Some(id)) if !is_event(&id) => {
                    let rel = relations.peek().clone().unwrap_or_default();
                    let follow = ws.follow.peek().clone();
                    let (nodes, _, _) = cut(
                        without(
                            with_reads(
                                build(&w, follow.as_deref(), &rel, &extra.peek(), usize::MAX),
                                &ws.reads.peek(),
                                follow.as_deref(),
                            ),
                            &families.peek(),
                        ),
                        cap(),
                    );
                    let title = nodes
                        .iter()
                        .find(|n| n.id == id)
                        .map(|n| n.title.clone())
                        .unwrap_or_default();
                    open_offer(id, title, nodes.into_iter().map(|n| n.id).collect());
                }
                ("drop", Some(_)) => {
                    let placed = graph_viewer::positions(GRAPH_HOST).await;
                    positions.with_mut(|m| m.extend(placed));
                    if ws.can_write {
                        // Kept for everyone who opens the case.
                        save(positions.peek().clone());
                    }
                }
                _ => {}
            }
        }
    });

    let follow = (ws.follow)();
    let rel = relations.read().clone().unwrap_or_default();
    let all = with_reads(
        build(&workspace, follow.as_deref(), &rel, &extra(), usize::MAX),
        &ws.reads.read(),
        follow.as_deref(),
    );
    // Nodes per family before filtering, for the legend.
    let mut per_family: HashMap<&'static str, usize> = HashMap::new();
    for n in &all.0 {
        let f = if is_evidence(n.family) {
            EVIDENCE
        } else {
            n.family
        };
        *per_family.entry(f).or_default() += 1;
    }
    // The family « other » is told apart by type, each with its icon and colour (D1511).
    let mut per_type: std::collections::BTreeMap<String, usize> = Default::default();
    for n in all.0.iter().filter(|n| n.family == "other") {
        *per_type.entry(n.type_key.clone()).or_default() += 1;
    }
    let type_chips: Vec<(String, String, usize)> = {
        let types = types.read();
        let types = types.as_deref().unwrap_or_default();
        per_type
            .into_iter()
            .map(|(k, c)| (type_label_of(types, &k), k, c))
            .collect()
    };
    let (nodes, edges, hidden) = cut(without(all, &families.read()), cap());
    let (cursor, history) = (ws.at(), (ws.history)());
    let mut fade = faded(&nodes, &edges, cursor);
    let later: Vec<bool> = fade.iter().map(|f| *f && history).collect();
    let path = (ws.path)();
    if !path.is_empty() {
        for (f, n) in fade.iter_mut().zip(&nodes) {
            *f = !path.iter().any(|o| o.id == n.id);
        }
    }
    let pos = positions();
    let raw = |i: usize| pos.get(&nodes[i].id).copied().unwrap_or((500.0, 300.0));
    let points: Vec<(f64, f64)> = (0..nodes.len()).map(raw).collect();
    let (pw, ph) = match size() {
        (w, h) if w > 0.0 && h > 0.0 => (w, h),
        _ => crate::util::element_rect(SVG_ID).map_or((600.0, 288.0), |r| (r.2, r.3)),
    };
    let base = held().unwrap_or_else(|| Fit::new(&points, pw.max(200.0), ph.max(160.0)));
    let fit = base.view(zoom(), pan());
    let at = |i: usize| fit.px(points[i]);
    let selected = match (ws.sel)() {
        Sel::Event(id) | Sel::Object(id) => Some(id),
        Sel::None => None,
    };
    let focus = hover().or(selected.clone());
    let focus_idx = focus
        .as_ref()
        .and_then(|f| nodes.iter().position(|n| &n.id == f));
    let near: HashSet<usize> = edges
        .iter()
        .filter(|e| Some(e.a) == focus_idx || Some(e.b) == focus_idx)
        .flat_map(|e| [e.a, e.b])
        .collect();
    let show_all_labels = nodes.len() <= LABELS_UNDER;
    let empty = nodes.is_empty();
    let is_event: HashSet<String> = workspace
        .events
        .iter()
        .map(|e| e.event.id.clone())
        .collect();

    let on_move = move |e: PointerEvent| {
        let c = e.client_coordinates();
        if let Some((start, from)) = panning() {
            pan.set((from.0 + c.x - start.0, from.1 + c.y - start.1));
            return;
        }
        let Some((id, _)) = drag() else { return };
        if let Some((l, t, _, _)) = crate::util::element_rect(SVG_ID) {
            let p = fit.layout_of((c.x - l, c.y - t));
            positions.with_mut(|m| {
                m.insert(id.clone(), p);
            });
            drag.set(Some((id, true)));
        }
    };
    let select = move |id: String, event: bool| {
        if event {
            ws.pick_event(id);
        } else if id.starts_with(SEEN) {
            let mut open = ws.read_open;
            open.set(read_of(&ws.reads.peek(), &id));
        } else {
            let mut sel = ws.sel;
            sel.set(Sel::Object(id));
        }
    };
    // The background: a press pans the view, the wheel zooms around the
    // pointer (the point under it stays put).
    let on_press = move |e: PointerEvent| {
        let c = e.client_coordinates();
        panning.set(Some(((c.x, c.y), pan())));
    };
    let on_wheel = move |e: WheelEvent| {
        e.prevent_default();
        let Some((l, t, w, h)) = crate::util::element_rect(SVG_ID) else {
            return;
        };
        let c = e.client_coordinates();
        let dy = e.delta().strip_units().y;
        let (z, p) = (zoom(), pan());
        let next = (z * if dy < 0.0 { 1.15 } else { 1.0 / 1.15 }).clamp(0.3, 6.0);
        let (sx, sy) = (c.x - l - w / 2.0, c.y - t - h / 2.0);
        zoom.set(next);
        pan.set((sx - (sx - p.0) * next / z, sy - (sy - p.1) * next / z));
    };
    let on_up = {
        let is_event = is_event.clone();
        move |e: PointerEvent| {
            panning.set(None);
            if let Some((id, moved)) = drag() {
                if !moved {
                    select(id.clone(), is_event.contains(&id));
                    return drag.set(None);
                }
                // The release point itself: the last move may not have landed.
                let c = e.client_coordinates();
                if let Some((l, t, _, _)) = crate::util::element_rect(SVG_ID) {
                    let p = fit.layout_of((c.x - l, c.y - t));
                    positions.with_mut(|m| {
                        m.insert(id.clone(), p);
                    });
                }
                if ws.can_write {
                    // Kept for everyone who opens the case.
                    save(positions.peek().clone());
                }
            }
            drag.set(None);
        }
    };
    // Leaving the panel mid-drag drops the node there (a drop near the edge
    // used to be lost).
    let on_leave = move |_| {
        panning.set(None);
        if drag().is_some_and(|(_, moved)| moved) && ws.can_write {
            save(positions.peek().clone());
        }
        drag.set(None);
    };
    let shown: Vec<String> = nodes
        .iter()
        .filter(|n| !n.id.starts_with(SEEN))
        .map(|n| n.id.clone())
        .collect();
    let svg_mode = sigma() == Some(false);
    let on_sigma = sigma() == Some(true);
    let cam = move |method: &'static str| {
        spawn(async move {
            graph_viewer::act(GRAPH_HOST, method).await;
        });
    };
    let add_picked = {
        let shown = shown.clone();
        move |_| {
            let Some(o) = offer() else { return };
            let input = ExpandInput {
                object_id: o.node.clone(),
                exclude: shown.clone(),
                pick: Some(
                    o.ticked
                        .iter()
                        .filter_map(|i| o.facets.get(*i).cloned())
                        .collect(),
                ),
            };
            let id = ws.case_id.peek().clone();
            offer.set(None);
            spawn(async move {
                match api::cases::expand(&id, &input).await {
                    Ok(r) => extra.with_mut(|x| x.push(r)),
                    Err(e) => toasts::error(e),
                }
            });
        }
    };
    // Keep: the added neighbours join the case as undated pieces.
    let keep = move |_| {
        let added: Vec<String> = extra()
            .iter()
            .flat_map(|x| x.nodes.iter().map(|n| n.id.clone()))
            .collect();
        let id = ws.case_id.peek().clone();
        spawn(async move {
            for object_id in added {
                let input = CaseAttachInput {
                    object_id,
                    ..Default::default()
                };
                if let Err(e) = api::cases::attach(&id, &input).await {
                    toasts::error(e);
                    break;
                }
            }
            extra.set(Vec::new());
            ws.reload();
        });
    };

    rsx! {
        section {
            id: "cw-graph-box",
            class: "absolute inset-0",
            "aria-label": t!("cw-links"),
            // Floating tools, top right (the "+" sits top left).
            div {
                class: "absolute right-3 top-3 z-20 flex flex-wrap items-center gap-1 rounded-lg border border-line bg-surface px-2 py-1 shadow-sm",
                title: t!("cw-graph-help"),
                if hidden > 0 {
                    span { class: "text-xs text-slate", {t!("cw-graph-hidden", count : hidden)} }
                }
                // Filterable legend: a family per chip, with its count (K50).
                for f in FAMILIES.iter().copied().filter(|f| *f != "other" && per_family.contains_key(f)) {
                    button {
                        key: "{f}",
                        r#type: "button",
                        class: "rounded-full border px-2 py-0.5 text-xs",
                        class:
                        if families.read().contains(f) {
                            "border-line text-slate line-through"
                        } else {
                            "border-line-strong text-ink"
                        },
                        "aria-pressed": !families.read().contains(f),
                        "data-testid": "cw-family-{f}",
                        onclick: move |_| {
                            families
                                .with_mut(|h| {
                                    if !h.remove(f) {
                                        h.insert(f.to_string());
                                    }
                                });
                        },
                        span {
                            class: "mr-1 inline-block h-2 w-2 rounded-full align-middle",
                            style: "background: var(--color-{family_token(f)})",
                        }
                        {t!("cw-graph-family", family : f, count : per_family[f])}
                    }
                }
                for (name, k, count) in type_chips {
                    TypeChip {
                        key: "{k}",
                        type_key: k.clone(),
                        name,
                        count,
                        families,
                    }
                }
                if follow.is_some() {
                    button {
                        class: BTN_GHOST,
                        r#type: "button",
                        onclick: move |_| {
                            let mut f = ws.follow;
                            f.set(None);
                        },
                        {t!("cw-show-all")}
                    }
                }
                div { class: "flex items-center gap-1",
                    if !extra().is_empty() {
                        button {
                            class: BTN_GHOST,
                            r#type: "button",
                            "data-testid": "case-expand-undo",
                            onclick: move |_| {
                                extra
                                    .with_mut(|x| {
                                        x.pop();
                                    })
                            },
                            {t!("cw-expand-undo")}
                        }
                        if ws.can_write {
                            button {
                                class: BTN_SECONDARY_SM,
                                r#type: "button",
                                "data-testid": "case-expand-keep",
                                onclick: keep,
                                {t!("cw-expand-keep")}
                            }
                        }
                    }
                    button {
                        class: BTN_GHOST,
                        r#type: "button",
                        "aria-label": t!("cw-zoom-out"),
                        onclick: move |_| {
                            if on_sigma {
                                cam("zoomOut");
                            } else {
                                zoom.set((zoom() / 1.25).max(0.3));
                            }
                        },
                        "−"
                    }
                    button {
                        class: BTN_GHOST,
                        r#type: "button",
                        "aria-label": t!("cw-zoom-in"),
                        onclick: move |_| {
                            if on_sigma {
                                cam("zoomIn");
                            } else {
                                zoom.set((zoom() * 1.25).min(6.0));
                            }
                        },
                        "+"
                    }
                    if on_sigma && !orbit().is_empty() {
                        button {
                            class: BTN_GHOST,
                            r#type: "button",
                            title: t!("cw-graph-back-help"),
                            "data-testid": "cw-graph-back",
                            onclick: move |_| {
                                orbit.with_mut(|t| t.pop());
                            },
                            {t!("cw-graph-back")}
                        }
                    }
                    if on_sigma {
                        div {
                            class: "flex",
                            role: "group",
                            "aria-label": t!("cw-graph-view"),
                            for (key, label, help) in [
                                ("force", t!("cw-graph-network"), t!("cw-graph-network-help")),
                                ("clusters", t!("cw-graph-clusters"), t!("cw-graph-clusters-help")),
                                ("hierarchy", t!("cw-graph-hierarchy"), t!("cw-graph-hierarchy-help")),
                            ]
                            {
                                button {
                                    key: "{key}",
                                    class:
                                    if view() == key && orbit().is_empty() {
                                        format!("{BTN_GHOST} bg-signal-soft")
                                    } else {
                                        BTN_GHOST.to_string()
                                    },
                                    r#type: "button",
                                    title: help,
                                    "aria-pressed": view() == key && orbit().is_empty(),
                                    "data-testid": "cw-graph-view-{key}",
                                    onclick: move |_| {
                                        view.set(key);
                                        orbit.set(Vec::new());
                                    },
                                    {label}
                                }
                            }
                        }
                    }
                    button {
                        class: BTN_GHOST,
                        r#type: "button",
                        title: t!("cw-graph-fit-help"),
                        onclick: move |_| {
                            if on_sigma {
                                cam("fit");
                            }
                            zoom.set(1.0);
                            pan.set((0.0, 0.0));
                        },
                        {t!("cw-fit")}
                    }
                    button {
                        class: BTN_GHOST,
                        r#type: "button",
                        title: t!("cw-graph-relayout-help"),
                        onclick: move |_| {
                            positions.set(HashMap::new());
                            relayout += 1;
                            if on_sigma {
                                cam("relayout");
                            }
                            if ws.can_write {
                                save(HashMap::new());
                            }
                        },
                        {t!("cw-graph-relayout")}
                    }
                }
            }
            if !svg_mode {
                div {
                    id: GRAPH_HOST,
                    class: "absolute inset-0",
                    role: "img",
                    "aria-label": t!("cw-links"),
                    "data-testid": "case-graph",
                }
            }
            if svg_mode && !empty {
                p {
                    class: "absolute bottom-2 left-2 z-10 rounded-md border border-line bg-surface px-2 py-0.5 text-xs text-slate",
                    "data-testid": "case-graph-simplified",
                    {t!("cw-graph-simplified")}
                }
            }
            if empty {
                p { class: "absolute inset-0 grid place-items-center p-4 text-center text-sm text-slate",
                    {t!("cw-links-empty")}
                }
            } else if svg_mode {
                svg {
                    id: SVG_ID,
                    class: "absolute inset-0 block h-full w-full touch-none select-none",
                    view_box: "0 0 {fit.w} {fit.h}",
                    preserve_aspect_ratio: "none",
                    role: "img",
                    "aria-label": t!("cw-links"),
                    "data-testid": "case-graph",
                    onpointerdown: on_press,
                    onwheel: on_wheel,
                    onpointermove: on_move,
                    onpointerup: on_up,
                    onpointerleave: on_leave,
                    for (k, e) in edges.iter().enumerate() {
                        {
                            let ((x1, y1), (x2, y2)) = (at(e.a), at(e.b));
                            let (dash, shown, label) = match &e.kind {
                                EdgeKind::Role { role, .. } => ("none", Shown::Live, role_label(role)),
                                EdgeKind::Relation { link_type, from, to, composed } => {
                                    (
                                        if *composed { "2 4" } else { "6 5" },
                                        relation_at(*from, *to, cursor),
                                        link_type.replace('_', " "),
                                    )
                                }
                            };
                            let live = shown != Shown::Gone && !(history && shown == Shown::Ahead)
                                && !later[e.a] && !later[e.b];
                            let dim = fade[e.a] || fade[e.b] || shown == Shown::Ahead;
                            let lit = Some(e.a) == focus_idx || Some(e.b) == focus_idx;
                            rsx! {
                                g { key: "e{k}", class: if !live { "hidden" } else if dim { "opacity-25" },
                                    line {
                                        x1: "{x1}",
                                        y1: "{y1}",
                                        x2: "{x2}",
                                        y2: "{y2}",
                                        stroke: if lit { "var(--color-signal, #1f6f8b)" } else { "var(--color-line-strong, #c3cbd3)" },
                                        stroke_width: if lit { "2.5" } else { "1.5" },
                                        stroke_dasharray: dash,
                                    }
                                    if lit {
                                        text {
                                            x: "{(x1 + x2) / 2.0}",
                                            y: "{(y1 + y2) / 2.0 - 4.0}",
                                            text_anchor: "middle",
                                            font_size: "12",
                                            fill: "var(--color-slate, #4c5966)",
                                            "{label}"
                                        }
                                    }
                                }
                            }
                        }
                    }
                    for (i, n) in nodes.iter().enumerate() {
                        {
                            let (x, y) = at(i);
                            let event = n.event_from.is_some() || is_event.contains(&n.id);
                            let on = selected.as_ref() == Some(&n.id);
                            let label = show_all_labels || on || Some(i) == focus_idx || near.contains(&i);
                            let id = n.id.clone();
                            let (hid, hid2) = (n.id.clone(), n.id.clone());
                            let dbl = (n.id.clone(), n.title.clone());
                            let shown = shown.clone();
                            rsx! {
                                g {
                                    key: "{n.id}",
                                    class: if later[i] { "hidden" } else if fade[i] { "cursor-pointer opacity-30" } else { "cursor-pointer" },
                                    "data-testid": "case-graph-node",
                                    onpointerdown: move |e: PointerEvent| {
                                        e.stop_propagation();
                                        drag.set(Some((id.clone(), false)));
                                        held.set(Some(base));
                                    },
                                    onpointerenter: move |_| hover.set(Some(hid.clone())),
                                    onpointerleave: move |_| {
                                        if hover() == Some(hid2.clone()) {
                                            hover.set(None);
                                        }
                                    },
                                    ondoubleclick: move |_| {
                                        if !event {
                                            open_offer(dbl.0.clone(), dbl.1.clone(), shown.clone());
                                        }
                                    },
                                    if event {
                                        rect {
                                            x: "{x - 8.0}",
                                            y: "{y - 8.0}",
                                            width: "16",
                                            height: "16",
                                            transform: "rotate(45 {x} {y})",
                                            fill: if on { "var(--color-signal, #1f6f8b)" } else { "var(--color-surface, #fff)" },
                                            stroke: "var(--color-ink, #1b2733)",
                                            stroke_width: "2",
                                        }
                                    } else {
                                        circle {
                                            cx: "{x}",
                                            cy: "{y}",
                                            r: "9",
                                            fill: if on { SIGNAL } else { SIGNAL_SOFT },
                                            stroke: "var(--color-signal, #1f6f8b)",
                                            stroke_width: "2",
                                            stroke_dasharray: if n.extra { "3 3" } else { "none" },
                                        }
                                    }
                                    if label {
                                        text {
                                            x: "{x}",
                                            y: "{y + 24.0}",
                                            text_anchor: "middle",
                                            font_size: "13",
                                            fill: "var(--color-ink, #1b2733)",
                                            "{model::short(&n.title, 22)}"
                                        }
                                    }
                                    title { "{n.title}" }
                                }
                            }
                        }
                    }
                }
            }
            if let Some(o) = offer() {
                div {
                    class: "pnex-pop-in absolute inset-x-3 top-12 z-10 space-y-2 rounded-md border border-line-strong bg-surface p-3 shadow-lg",
                    role: "dialog",
                    "aria-label": t!("cw-expand-title", name : o.title.clone()),
                    "data-testid": "case-expand",
                    p { class: "text-sm font-medium text-ink",
                        {t!("cw-expand-title", name : o.title.clone())}
                    }
                    for (i, f) in o.facets.iter().enumerate() {
                        label {
                            key: "{i}",
                            class: "flex items-center gap-2 text-sm text-ink",
                            input {
                                r#type: "checkbox",
                                checked: o.ticked.contains(&i),
                                onchange: move |_| {
                                    offer
                                        .with_mut(|x| {
                                            if let Some(x) = x {
                                                if !x.ticked.remove(&i) {
                                                    x.ticked.insert(i);
                                                }
                                            }
                                        })
                                },
                            }
                            "{f.link_type.replace('_', \" \")} · {f.type_key} ({f.count})"
                        }
                    }
                    div { class: "flex justify-end gap-2",
                        button {
                            class: BTN_GHOST,
                            r#type: "button",
                            onclick: move |_| offer.set(None),
                            {t!("common-cancel")}
                        }
                        button {
                            class: BTN_PRIMARY_SM,
                            r#type: "button",
                            disabled: o.ticked.is_empty(),
                            "data-testid": "case-expand-add",
                            onclick: add_picked,
                            {t!("cw-expand-add")}
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pnex_core::ontology::api::{CaseAttachment, CaseEvent, ObjectView};
    use serde_json::json;

    fn obj(id: &str) -> ObjectRef {
        ObjectRef {
            id: id.into(),
            type_key: "person".into(),
            title: id.into(),
            native_id: String::new(),
        }
    }

    fn event(id: &str, at: &str, attached: &[&str]) -> CaseEvent {
        let view: ObjectView = serde_json::from_value(json!({
            "id": id, "type_key": "event", "title": id, "native_id": "", "system": false,
            "properties": {"occurred": {"from": at, "to": at, "precision": "instant"}},
            "version": 1, "valid_from": "", "created_at": "", "updated_at": "",
        }))
        .unwrap();
        CaseEvent {
            event: view,
            attachments: attached
                .iter()
                .map(|o| CaseAttachment {
                    link_id: 1,
                    object: obj(o),
                    role: "actor".into(),
                    detail: None,
                })
                .collect(),
        }
    }

    fn workspace(events: Vec<CaseEvent>, undated: &[&str]) -> CaseWorkspace {
        let case: ObjectView = serde_json::from_value(json!({
            "id": "c", "type_key": "case", "title": "c", "native_id": "", "system": false,
            "properties": {}, "version": 1, "valid_from": "", "created_at": "", "updated_at": "",
        }))
        .unwrap();
        CaseWorkspace {
            case,
            events,
            undated: undated.iter().map(|u| obj(u)).collect(),
            zones: Vec::new(),
            places: Vec::new(),
            parents: Vec::new(),
            children: Vec::new(),
            checks: Vec::new(),
            contained: Default::default(),
        }
    }

    #[test]
    fn sub_cases_are_nodes_tied_to_what_they_share() {
        let mut w = workspace(vec![], &["a", "b"]);
        w.children = vec![pnex_core::ontology::api::CaseChild {
            case: ObjectRef {
                type_key: "case".into(),
                ..obj("sub")
            },
            members: 3,
            shared: vec!["b".into(), "gone".into()],
        }];
        let (nodes, edges, _) = build(&w, None, &[], &[], CAP);
        let ids: Vec<&str> = nodes.iter().map(|n| n.id.as_str()).collect();
        assert_eq!(ids, ["a", "b", "sub"]);
        assert_eq!(nodes[2].type_key, "case");
        assert_eq!(edges.len(), 1);
        assert_eq!((edges[0].a, edges[0].b), (2, 1));
        // Following one actor narrows to its events: no sub-case then.
        assert!(build(&w, Some("a"), &[], &[], CAP).0.is_empty());
    }

    #[test]
    fn what_the_reads_looked_at_is_one_tree_per_environment() {
        let read = |id: &str, env: &str, things: Value| -> OutpostActionView {
            serde_json::from_value(json!({
                "id": id, "outpost_id": "o", "environment": env, "name": "r", "version": 1,
                "params": {}, "requested_by": "user:1", "case_id": "c", "state": "succeeded",
                "truncated": false, "created_at": "2026-01-01T00:00:00Z", "things": things,
            }))
            .unwrap()
        };
        let t = |id: &str, name: &str, inside: Value| json!({ "id": id, "kind": "k", "name": name, "inside": inside });
        let reads = [
            // An event only knows the namespace of its pod.
            read(
                "2",
                "prod",
                json!([
                    t("c", "c", Value::Null),
                    t("c/app", "app", json!("c")),
                    t("c/app/pod", "pod", json!("c/app"))
                ]),
            ),
            read(
                "1",
                "prod",
                json!([
                    t("c", "c", Value::Null),
                    t("c/app", "app", json!("c")),
                    t("c/app/api", "api", json!("c/app")),
                    t("c/app/pod", "pod", json!("c/app/api"))
                ]),
            ),
            read("0", "test", json!([t("db", "db", Value::Null)])),
            read("x", "old", json!([])),
        ];
        let (nodes, edges, _) = with_reads(Default::default(), &reads, None);
        let title = |i: usize| nodes[i].title.as_str();
        let mut lines: Vec<_> = edges.iter().map(|e| (title(e.a), title(e.b))).collect();
        lines.sort();
        assert_eq!(
            lines,
            [
                ("api", "pod"),
                ("app", "api"),
                ("c", "app"),
                ("prod", "c"),
                ("test", "db")
            ]
        );
        assert_eq!(nodes.len(), 7);
        // A click opens the latest read that saw it.
        assert_eq!(read_of(&reads, "seen:prod/c/app/pod").as_deref(), Some("2"));
        assert_eq!(read_of(&reads, "seen:prod/c/app/api").as_deref(), Some("1"));
        assert_eq!(read_of(&reads, "seen:old"), None);
        assert!(with_reads(Default::default(), &reads, Some("ann"))
            .0
            .is_empty());
    }

    #[test]
    fn hidden_evidence_folds_into_badges() {
        let mut w = workspace(
            vec![event("e1", "2025-01-01T10:00:00Z", &["ann", "c1", "c2"])],
            &[],
        );
        for a in w.events[0]
            .attachments
            .iter_mut()
            .filter(|a| a.object.id != "ann")
        {
            a.object.type_key = "claim".into();
        }
        let rel = LinkView {
            revision: String::new(),
            id: 9,
            link_type: "about".into(),
            source: ObjectRef {
                type_key: "claim".into(),
                ..obj("c1")
            },
            target: obj("ann"),
            attributes: Default::default(),
            valid_from: "2025-01-01T09:00:00Z".into(),
            valid_to: None,
            source_ref: None,
            history: None,
            composed: false,
        };
        let full = build(&w, None, &[rel], &[], CAP);
        assert_eq!(full.0.len(), 4);
        let hide = HashSet::from([EVIDENCE.to_string()]);
        let (nodes, edges, _) = without(full.clone(), &hide);
        let count = |id: &str| nodes.iter().find(|n| n.id == id).unwrap().evidence;
        assert_eq!(nodes.len(), 2);
        // Two claims on the event; one of them is about Ann.
        assert_eq!((count("e1"), count("ann")), (2, 1));
        assert_eq!(edges.len(), 1);
        assert!(edges.iter().all(|e| e.a < nodes.len() && e.b < nodes.len()));
        // Nothing hidden: nothing folded.
        let (all, _, _) = without(full, &HashSet::new());
        assert!(all.iter().all(|n| n.evidence == 0) && all.len() == 4);
    }

    #[test]
    fn bipartite_nodes_shared_objects_and_fading_by_the_cursor() {
        let w = workspace(
            vec![
                event("e1", "2025-01-01T10:00:00Z", &["ann", "bob"]),
                event("e2", "2025-01-01T12:00:00Z", &["bob", "carl"]),
            ],
            &["memo"],
        );
        let rel = LinkView {
            revision: String::new(),
            id: 9,
            link_type: "knows".into(),
            source: obj("ann"),
            target: obj("carl"),
            attributes: Default::default(),
            valid_from: "2025-01-01T11:00:00Z".into(),
            valid_to: None,
            source_ref: None,
            history: None,
            composed: false,
        };
        let (nodes, edges, hidden) = build(&w, None, &[rel], &[], CAP);
        let ids: Vec<&str> = nodes.iter().map(|n| n.id.as_str()).collect();
        assert_eq!(ids, ["e1", "ann", "bob", "e2", "carl", "memo"]);
        assert_eq!((edges.len(), hidden), (5, 0));
        // At 11:00: e2 is ahead; Bob is on e1 too, Carl's relation has begun.
        let t = model::ms("2025-01-01T11:00:00Z").unwrap();
        let f = faded(&nodes, &edges, t);
        assert_eq!(f, [false, false, false, true, false, false]);
        // A minute before, nothing of Carl had begun.
        assert!(faded(&nodes, &edges, t - 60_000)[4]);
        // The relation is live from 11:00, ahead before, gone once closed.
        assert_eq!(relation_at(Some(t), None, t), Shown::Live);
        assert_eq!(relation_at(Some(t), None, t - 1), Shown::Ahead);
        assert_eq!(relation_at(None, Some(t), t), Shown::Gone);
        // Following Ann keeps e1 and what it involves only.
        let (n2, _, _) = build(&w, Some("ann"), &[], &[], CAP);
        assert_eq!(n2.len(), 3);
    }

    #[test]
    fn the_fit_maps_both_ways_and_keeps_the_aspect() {
        let f = Fit::new(&[(0.0, 0.0), (1000.0, 100.0)], 600.0, 300.0);
        let (a, b) = (f.px((0.0, 0.0)), f.px((1000.0, 100.0)));
        assert!(a.0 >= 39.9 && b.0 <= 560.1, "{a:?} {b:?}");
        // Same scale on both axes.
        assert!(((b.0 - a.0) / 1000.0 - (b.1 - a.1) / 100.0).abs() < 1e-9);
        let back = f.layout_of(f.px((250.0, 50.0)));
        assert!((back.0 - 250.0).abs() < 1e-9 && (back.1 - 50.0).abs() < 1e-9);
        // A tiny graph is not blown up past 1.5 ×.
        let g = Fit::new(&[(0.0, 0.0), (10.0, 10.0)], 600.0, 300.0);
        assert!((g.px((10.0, 0.0)).0 - g.px((0.0, 0.0)).0 - 15.0).abs() < 1e-9);
    }

    #[test]
    fn every_investigation_type_has_a_colour_family() {
        let pack = include_str!("../../../../../pnex-backend/packs/investigation.yaml");
        let types = pack
            .split("\nlink_types:")
            .next()
            .unwrap()
            .split("\ntypes:")
            .nth(1)
            .unwrap();
        let keys: Vec<&str> = types
            .lines()
            .filter_map(|l| l.strip_prefix("  - key: "))
            .collect();
        assert!(keys.contains(&"person"), "{keys:?}");
        for k in keys {
            assert_ne!(family(k), "other", "type `{k}` needs a family in graph.rs");
        }
        // Media coverage: outlets and parties read as organizations.
        assert_eq!(
            (family("media"), family("party")),
            ("organization", "organization")
        );
    }

    #[test]
    fn sigma_payloads_carry_families_and_the_cursor() {
        let mut w = workspace(
            vec![
                event("e1", "2025-01-01T10:00:00Z", &["ann"]),
                event("e2", "2025-01-01T12:00:00Z", &["carl"]),
            ],
            &[],
        );
        w.events[0].attachments[0].object.type_key = "organization".into();
        let rel = LinkView {
            revision: String::new(),
            id: 9,
            link_type: "member_of".into(),
            source: obj("ann"),
            target: obj("carl"),
            attributes: Default::default(),
            valid_from: "2025-01-01T11:00:00Z".into(),
            valid_to: None,
            source_ref: None,
            history: None,
            composed: false,
        };
        let (nodes, edges, _) = build(&w, None, std::slice::from_ref(&rel), &[], CAP);
        assert_eq!(
            (nodes[0].family, nodes[1].family),
            ("event", "organization")
        );
        // Role labels need the i18n runtime: the data is checked on objects
        // and a relation only.
        let loose = workspace(Vec::new(), &["ann", "carl"]);
        let (n2, e2, _) = build(&loose, None, &[rel], &[], CAP);
        let pos = HashMap::from([("ann".to_string(), (3.0, 4.0))]);
        let data = sigma_data(&n2, &e2, &pos, 1.6, &HashMap::new());
        assert_eq!(
            (
                data["nodes"][0]["event"].clone(),
                data["nodes"][0]["family"].clone()
            ),
            (json!(false), json!("person"))
        );
        assert_eq!(
            (data["nodes"][0]["x"].clone(), data["nodes"][1].get("x")),
            (json!(3.0), None)
        );
        assert_eq!(
            data["edges"][0],
            json!({"a": "ann", "b": "carl", "kind": "relation", "label": "member of", "link": "member_of", "composed": false})
        );
        // At 10:30: e2 and Carl ahead, the relation not yet valid.
        let t = model::ms("2025-01-01T10:30:00Z").unwrap();
        let state = sigma_state(&nodes, &edges, t, false, Some("ann"));
        assert_eq!(state["faded"], json!(["e2", "carl"]));
        assert_eq!(state["edges"], json!({"e2": "ahead"}));
        assert_eq!(state["selected"], "ann");
        // In history what lies ahead is left out, not faded.
        let state = sigma_state(&nodes, &edges, t, true, None);
        assert_eq!(state["later"], json!(["e2", "carl"]));
        assert_eq!(state["faded"], json!([]));
        assert_eq!(state["edges"], json!({"e2": "gone"}));
    }

    #[test]
    fn the_cap_counts_what_it_leaves_out() {
        let names: Vec<String> = (0..CAP + 5).map(|i| format!("o{i}")).collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let w = workspace(Vec::new(), &refs);
        let (nodes, _, hidden) = build(&w, None, &[], &[], CAP);
        assert_eq!((nodes.len(), hidden), (CAP, 5));
        // Sigma draws them all.
        let (nodes, _, hidden) = build(&w, None, &[], &[], SIGMA_CAP);
        assert_eq!((nodes.len(), hidden), (CAP + 5, 0));
    }

    #[test]
    fn a_hidden_family_makes_room_under_the_cap() {
        let mut w = workspace(Vec::new(), &["p1", "p2", "p3"]);
        for id in ["acme", "globex"] {
            w.undated.push(ObjectRef {
                type_key: "organization".into(),
                ..obj(id)
            });
        }
        let hide: HashSet<String> = ["person".to_string()].into();
        let (nodes, _, capped) = cut(without(build(&w, None, &[], &[], usize::MAX), &hide), 2);
        let ids: Vec<&str> = nodes.iter().map(|n| n.id.as_str()).collect();
        assert_eq!((ids, capped), (vec!["acme", "globex"], 0));
        let (nodes, _, capped) = cut(build(&w, None, &[], &[], usize::MAX), 2);
        assert_eq!((nodes.len(), capped), (2, 3));
    }

    #[test]
    fn events_can_be_hidden_like_any_family() {
        let w = workspace(vec![event("e1", "2025-01-01T00:00:00Z", &["p1"])], &["p1"]);
        let all = build(&w, None, &[], &[], usize::MAX);
        assert!(all.0.iter().any(|n| n.family == "event"));
        assert!(FAMILIES.contains(&"event"), "no chip to hide them");
        let hide: HashSet<String> = ["event".to_string()].into();
        let (nodes, edges, _) = cut(without(all, &hide), usize::MAX);
        let ids: Vec<&str> = nodes.iter().map(|n| n.id.as_str()).collect();
        assert_eq!((ids, edges.len()), (vec!["p1"], 0));
    }

    #[test]
    fn linked_nodes_win_the_cap() {
        let mut w = workspace(Vec::new(), &["p1", "p2", "p3"]);
        for id in ["acme", "globex"] {
            w.undated.push(ObjectRef {
                type_key: "organization".into(),
                ..obj(id)
            });
        }
        let link = LinkView {
            revision: String::new(),
            id: 1,
            link_type: "employs".into(),
            source: obj("globex"),
            target: obj("p3"),
            attributes: Default::default(),
            valid_from: "2025-01-01T00:00:00Z".into(),
            valid_to: None,
            source_ref: None,
            history: None,
            composed: false,
        };
        let (nodes, edges, capped) = cut(build(&w, None, &[link], &[], usize::MAX), 3);
        let ids: Vec<&str> = nodes.iter().map(|n| n.id.as_str()).collect();
        assert_eq!((ids, capped), (vec!["p1", "p3", "globex"], 2));
        assert_eq!((edges.len(), edges[0].a, edges[0].b), (1, 2, 1));
    }
}
