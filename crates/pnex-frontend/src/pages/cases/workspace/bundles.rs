//! Bundles of the Story view (cases.md §3.13, D1130–D1132): which member
//! gathers which, and when, then where each band and thread goes. Pure: the
//! view draws what this computes.

use std::collections::{BTreeMap, HashMap, HashSet};

use pnex_core::ontology::api::LinkView;
use pnex_core::ontology::BundleEnd;

/// Nesting depth drawn at most (D1132).
pub(super) const MAX_DEPTH: usize = 3;
/// Height of a band's title row; a closed band is this row alone.
pub(super) const HEADER: f64 = 30.0;
/// Height of one thread row.
pub(super) const ROW: f64 = 34.0;
/// Space under the last row of a band.
const PAD: f64 = 10.0;

/// A member held by a container over a span (Unix ms; an open end = always).
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Hold {
    pub container: String,
    pub member: String,
    pub from: Option<i64>,
    pub to: Option<i64>,
}

impl Hold {
    fn open_at(&self, t: i64) -> bool {
        self.from.is_none_or(|f| f <= t) && self.to.is_none_or(|e| t < e)
    }
}

/// The holds of a case: its bundle links, dated, and its containment, always.
pub(super) fn holds(
    relations: &[LinkView],
    contained: &BTreeMap<String, String>,
    end: impl Fn(&str) -> Option<BundleEnd>,
) -> Vec<Hold> {
    let mut out: Vec<Hold> = contained
        .iter()
        .map(|(m, c)| Hold {
            container: c.clone(),
            member: m.clone(),
            from: None,
            to: None,
        })
        .collect();
    for l in relations {
        let Some(e) = end(&l.link_type) else {
            continue;
        };
        let (c, m) = match e {
            BundleEnd::Source => (&l.source, &l.target),
            BundleEnd::Target => (&l.target, &l.source),
        };
        if c.id != m.id {
            out.push(Hold {
                container: c.id.clone(),
                member: m.id.clone(),
                from: super::model::ms(&l.valid_from),
                to: l.valid_to.as_deref().and_then(super::model::ms),
            });
        }
    }
    out
}

/// The containers of `member` among `allowed`, the chosen one first: the
/// pin of the case, else the oldest hold (D1132).
fn ranked<'a>(
    holds: &'a [Hold],
    member: &str,
    open: impl Fn(&Hold) -> bool,
    allowed: &HashSet<String>,
    pins: &BTreeMap<String, String>,
) -> Vec<&'a str> {
    let mut found: Vec<&Hold> = holds
        .iter()
        .filter(|h| h.member == member && allowed.contains(&h.container) && open(h))
        .collect();
    found.sort_by(|a, b| {
        let pinned = |h: &Hold| pins.get(member) != Some(&h.container);
        (pinned(a), a.from.unwrap_or(i64::MIN), &a.container).cmp(&(
            pinned(b),
            b.from.unwrap_or(i64::MIN),
            &b.container,
        ))
    });
    let mut out: Vec<&str> = Vec::new();
    for h in found {
        if !out.contains(&h.container.as_str()) {
            out.push(&h.container);
        }
    }
    out
}

/// The bundle `member` runs in at `t`, if any.
pub(super) fn holder_at(
    holds: &[Hold],
    member: &str,
    t: i64,
    allowed: &HashSet<String>,
    pins: &BTreeMap<String, String>,
) -> Option<String> {
    ranked(holds, member, |h| h.open_at(t), allowed, pins)
        .first()
        .map(|c| c.to_string())
}

/// Every bundle `member` ever runs in: more than one offers a pin.
pub(super) fn holders(holds: &[Hold], member: &str, allowed: &HashSet<String>) -> Vec<String> {
    ranked(holds, member, |_| true, allowed, &BTreeMap::new())
        .into_iter()
        .map(str::to_string)
        .collect()
}

/// The fixed parent of each bundle inside another: the pin, else the oldest
/// hold, unless it closes a cycle or passes [`MAX_DEPTH`].
pub(super) fn nest(
    bundles: &[String],
    holds: &[Hold],
    pins: &BTreeMap<String, String>,
) -> HashMap<String, String> {
    let allowed: HashSet<String> = bundles.iter().cloned().collect();
    let mut parent: HashMap<String, String> = HashMap::new();
    for b in bundles {
        for c in ranked(holds, b, |_| true, &allowed, pins) {
            let mut up = Some(c);
            let mut cycle = false;
            while let Some(u) = up {
                cycle |= u == b;
                up = parent.get(u).map(String::as_str);
            }
            if !cycle {
                parent.insert(b.clone(), c.to_string());
                break;
            }
        }
    }
    // Too deep: the bundle comes out of its parent, its own bundles follow it.
    fn depth<'a>(parent: &'a HashMap<String, String>, mut id: &'a str) -> usize {
        let mut d = 1;
        while let Some(p) = parent.get(id) {
            d += 1;
            id = p;
        }
        d
    }
    while let Some(b) = bundles.iter().find(|b| depth(&parent, b) > MAX_DEPTH) {
        parent.remove(b);
    }
    parent
}

/// A band of the drawing, parents before their children.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Band {
    pub id: String,
    pub depth: usize,
    pub top: f64,
    pub bottom: f64,
    /// Drawn as one line (itself or a parent closed): its threads run on it.
    pub closed: bool,
    /// A closed parent hides it.
    pub hidden: bool,
}

/// Where everything goes. `ys[t][c]`: thread `t` at column `c`, the first
/// and last columns being the margins before and after the events.
#[derive(Debug, Clone, PartialEq, Default)]
pub(super) struct Plan {
    pub bands: Vec<Band>,
    pub ys: Vec<Vec<f64>>,
    /// The band each thread runs in at each event column (None = free).
    pub at: Vec<Vec<Option<String>>>,
    pub height: f64,
}

/// What [`plan`] lays out: the threads in order, the event instants, the
/// bundles in order with their parents, and the closed ones.
pub(super) struct PlanInput<'a> {
    pub threads: &'a [String],
    pub times: &'a [i64],
    pub bundles: &'a [String],
    pub parent: &'a HashMap<String, String>,
    pub holds: &'a [Hold],
    pub pins: &'a BTreeMap<String, String>,
    pub closed: &'a HashSet<String>,
}

pub(super) fn plan(i: &PlanInput) -> Plan {
    let allowed: HashSet<String> = i.bundles.iter().cloned().collect();
    let at: Vec<Vec<Option<String>>> = i
        .threads
        .iter()
        .map(|t| {
            i.times
                .iter()
                .map(|&ts| holder_at(i.holds, t, ts, &allowed, i.pins))
                .collect()
        })
        .collect();
    let mut bands: Vec<Band> = Vec::new();
    // Row of a thread in a band (None = the free rows under the bands).
    let mut rows: HashMap<(usize, Option<String>), f64> = HashMap::new();
    let mut y = 0.0;
    let tops: Vec<&String> = i
        .bundles
        .iter()
        .filter(|b| !i.parent.contains_key(*b))
        .collect();
    for b in tops {
        y = place(i, &at, b, 1, false, y, &mut bands, &mut rows) + PAD;
    }
    for (t, cols) in at.iter().enumerate() {
        if cols.iter().any(Option::is_none) {
            rows.insert((t, None), y + ROW / 2.0);
            y += ROW;
        }
    }
    let line = |id: &str| -> Option<f64> {
        // The outermost closed band holding `id` draws its threads.
        let mut up = Some(id.to_string());
        let mut hit = None;
        while let Some(u) = up {
            if i.closed.contains(&u) {
                hit = bands
                    .iter()
                    .find(|b| b.id == u)
                    .map(|b| b.top + HEADER / 2.0);
            }
            up = i.parent.get(&u).cloned();
        }
        hit
    };
    let ys: Vec<Vec<f64>> = at
        .iter()
        .enumerate()
        .map(|(t, cols)| {
            let mut v: Vec<f64> = cols
                .iter()
                .map(|g| match g {
                    Some(id) => line(id)
                        .or_else(|| rows.get(&(t, g.clone())).copied())
                        .unwrap_or(0.0),
                    None => rows.get(&(t, None)).copied().unwrap_or(0.0),
                })
                .collect();
            let (first, last) = (
                v.first().copied().unwrap_or(0.0),
                v.last().copied().unwrap_or(0.0),
            );
            v.insert(0, first);
            v.push(last);
            v
        })
        .collect();
    Plan {
        bands,
        ys,
        at,
        height: y,
    }
}

/// Places band `id` from `y` down and returns its bottom.
#[allow(clippy::too_many_arguments)]
fn place(
    i: &PlanInput,
    at: &[Vec<Option<String>>],
    id: &str,
    depth: usize,
    hidden: bool,
    y: f64,
    bands: &mut Vec<Band>,
    rows: &mut HashMap<(usize, Option<String>), f64>,
) -> f64 {
    let closed = hidden || i.closed.contains(id);
    let slot = bands.len();
    bands.push(Band {
        id: id.to_string(),
        depth,
        top: y,
        bottom: y + HEADER,
        closed,
        hidden,
    });
    let mut cursor = y + HEADER;
    if !closed {
        let key = Some(id.to_string());
        for (t, cols) in at.iter().enumerate() {
            if cols.contains(&key) {
                rows.insert((t, key.clone()), cursor + ROW / 2.0);
                cursor += ROW;
            }
        }
    }
    for child in i
        .bundles
        .iter()
        .filter(|b| i.parent.get(*b).map(String::as_str) == Some(id))
    {
        let bottom = place(i, at, child, depth + 1, closed, cursor, bands, rows);
        if !closed {
            cursor = bottom + PAD;
        }
    }
    if !closed {
        bands[slot].bottom = cursor;
    }
    bands[slot].bottom
}

#[cfg(test)]
mod tests {
    use super::*;
    use pnex_core::ontology::api::ObjectRef;

    fn obj(id: &str) -> ObjectRef {
        ObjectRef {
            id: id.into(),
            type_key: "x".into(),
            title: id.into(),
            native_id: String::new(),
        }
    }

    fn link(kind: &str, from: &str, to: &str, since: &str, until: Option<&str>) -> LinkView {
        LinkView {
            revision: String::new(),
            id: 0,
            link_type: kind.into(),
            source: obj(from),
            target: obj(to),
            attributes: Default::default(),
            valid_from: since.into(),
            valid_to: until.map(str::to_string),
            source_ref: None,
            history: None,
            composed: false,
        }
    }

    fn hold(c: &str, m: &str, from: Option<i64>, to: Option<i64>) -> Hold {
        Hold {
            container: c.into(),
            member: m.into(),
            from,
            to,
        }
    }

    fn set(ids: &[&str]) -> HashSet<String> {
        ids.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn the_declared_end_gathers_and_containment_always_does() {
        let end = |k: &str| match k {
            "employs" => Some(BundleEnd::Source),
            "published_by" => Some(BundleEnd::Target),
            _ => None,
        };
        let rel = [
            link(
                "employs",
                "org",
                "ann",
                "2025-01-01T00:00:00Z",
                Some("2025-03-01T00:00:00Z"),
            ),
            link(
                "published_by",
                "article",
                "site",
                "2025-02-01T00:00:00Z",
                None,
            ),
            link("knows", "ann", "bob", "2025-01-01T00:00:00Z", None),
            link("employs", "org", "org", "2025-01-01T00:00:00Z", None),
        ];
        let contained = BTreeMap::from([("pump".to_string(), "line".to_string())]);
        let h = holds(&rel, &contained, end);
        let pairs: Vec<(&str, &str, bool)> = h
            .iter()
            .map(|h| (h.container.as_str(), h.member.as_str(), h.to.is_some()))
            .collect();
        assert_eq!(
            pairs,
            [
                ("line", "pump", false),
                ("org", "ann", true),
                ("site", "article", false)
            ]
        );
        assert_eq!(h[0].from, None, "containment has no date");
    }

    #[test]
    fn one_bundle_at_a_time_pin_then_oldest() {
        let h = [
            hold("a", "m", Some(10), None),
            hold("b", "m", Some(5), Some(20)),
        ];
        let ok = set(&["a", "b"]);
        let none = BTreeMap::new();
        assert_eq!(holder_at(&h, "m", 7, &ok, &none).as_deref(), Some("b"));
        assert_eq!(
            holder_at(&h, "m", 12, &ok, &none).as_deref(),
            Some("b"),
            "the oldest"
        );
        assert_eq!(
            holder_at(&h, "m", 25, &ok, &none).as_deref(),
            Some("a"),
            "b has ended"
        );
        assert_eq!(holder_at(&h, "m", 2, &ok, &none), None);
        let pin = BTreeMap::from([("m".to_string(), "a".to_string())]);
        assert_eq!(holder_at(&h, "m", 12, &ok, &pin).as_deref(), Some("a"));
        assert_eq!(
            holder_at(&h, "m", 12, &set(&["a"]), &none).as_deref(),
            Some("a"),
            "b not drawn"
        );
        assert_eq!(holders(&h, "m", &ok), ["b", "a"]);
    }

    #[test]
    fn nesting_cuts_cycles_and_stays_three_deep() {
        let none = BTreeMap::new();
        let cycle = [hold("a", "b", Some(1), None), hold("b", "a", Some(2), None)];
        let ids: Vec<String> = ["a", "b"].map(String::from).to_vec();
        let p = nest(&ids, &cycle, &none);
        assert_eq!(p.len(), 1, "one link of the cycle is cut: {p:?}");
        let chain = [
            hold("a", "b", None, None),
            hold("b", "c", None, None),
            hold("c", "d", None, None),
        ];
        let ids: Vec<String> = ["a", "b", "c", "d"].map(String::from).to_vec();
        let p = nest(&ids, &chain, &none);
        assert_eq!(p.get("b").map(String::as_str), Some("a"));
        assert_eq!(p.get("c").map(String::as_str), Some("b"));
        assert_eq!(p.get("d"), None, "a fourth level comes out");
    }

    #[test]
    fn a_thread_leaves_one_band_for_another_and_a_closed_band_is_a_line() {
        let h = [
            hold("org", "ann", Some(0), Some(15)),
            hold("chan", "ann", Some(15), None),
        ];
        let threads = ["ann".to_string()];
        let bundles: Vec<String> = ["org", "chan"].map(String::from).to_vec();
        let parent = HashMap::new();
        let pins = BTreeMap::new();
        let open = HashSet::new();
        let input = PlanInput {
            threads: &threads,
            times: &[10, 20],
            bundles: &bundles,
            parent: &parent,
            holds: &h,
            pins: &pins,
            closed: &open,
        };
        let p = plan(&input);
        assert_eq!(p.at[0], [Some("org".to_string()), Some("chan".to_string())]);
        let (org, chan) = (&p.bands[0], &p.bands[1]);
        let y = &p.ys[0];
        assert_eq!(y.len(), 4, "two events and the two margins");
        assert!(org.top < y[1] && y[1] < org.bottom, "{p:?}");
        assert!(chan.top < y[2] && y[2] < chan.bottom, "{p:?}");
        let closed = set(&["chan"]);
        let p = plan(&PlanInput {
            closed: &closed,
            ..input
        });
        assert_eq!(
            p.ys[0][2],
            p.bands[1].top + HEADER / 2.0,
            "runs on the band's line"
        );
        assert_eq!(p.bands[1].bottom - p.bands[1].top, HEADER);
    }
}
