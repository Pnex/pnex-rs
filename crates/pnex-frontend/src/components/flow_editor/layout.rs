//! "Arrange" (flow-engine.md §3.11, D1112): one column per stage, left
//! to right, never wrapped into bands. A node sits level with its parents, so
//! a simple chain stays on one straight line. A node group is placed as one
//! block, its members laid out inside it by the same rules.

use std::collections::HashMap;

use pnex_core::{FlowGraph, Position};

use super::geometry::{self, NODE_W};
use super::groups::{EMPTY_H, EMPTY_W, HEAD, PAD};

const COL_GAP: f64 = 80.0;
const ROW_GAP: f64 = 32.0;

/// Arranges every node, group by group, then the whole graph.
pub fn auto_layout(graph: &mut FlowGraph) {
    let n = graph.nodes.len();
    let index: HashMap<String, usize> = graph
        .nodes
        .iter()
        .enumerate()
        .map(|(i, node)| (node.id.clone(), i))
        .collect();
    // (from, to, port) between node indexes.
    let edges: Vec<(usize, usize, usize)> = graph
        .nodes
        .iter()
        .enumerate()
        .flat_map(|(i, node)| {
            let index = &index;
            node.outputs.iter().flat_map(move |w| {
                w.targets
                    .iter()
                    .filter_map(move |t| index.get(t).map(|&j| (i, j, w.port)))
            })
        })
        .filter(|(i, j, _)| i != j)
        .collect();
    let size_of = |i: usize| (NODE_W, geometry::node_height_for(&graph.nodes[i]));
    let y_of = |i: usize| graph.nodes[i].position.map_or(0.0, |p| p.y);

    // Items: one per group (its members inside), one per other node.
    let mut item_of = vec![usize::MAX; n];
    // (size, member offsets from the item origin, group index)
    let mut items: Vec<((f64, f64), Vec<(usize, f64, f64)>, Option<usize>)> = Vec::new();
    let mut tie: Vec<f64> = Vec::new();
    for (g, group) in graph.groups.iter().enumerate() {
        let members: Vec<usize> = group
            .nodes
            .iter()
            .filter_map(|id| index.get(id).copied())
            .filter(|&i| item_of[i] == usize::MAX)
            .collect();
        for &m in &members {
            item_of[m] = items.len();
        }
        if members.is_empty() {
            items.push(((EMPTY_W, EMPTY_H), vec![], Some(g)));
            tie.push(group.position.map_or(0.0, |p| p.y));
            continue;
        }
        let local: HashMap<usize, usize> =
            members.iter().enumerate().map(|(k, &m)| (m, k)).collect();
        let inner_edges: Vec<(usize, usize, usize)> = edges
            .iter()
            .filter_map(|(a, b, p)| Some((*local.get(a)?, *local.get(b)?, *p)))
            .collect();
        let sizes: Vec<(f64, f64)> = members.iter().map(|&m| size_of(m)).collect();
        let ties: Vec<f64> = members.iter().map(|&m| y_of(m)).collect();
        let inner = place(&sizes, &inner_edges, &ties);
        let w = inner
            .iter()
            .zip(&sizes)
            .map(|(p, s)| p.0 + s.0)
            .fold(0.0, f64::max);
        let h = inner
            .iter()
            .zip(&sizes)
            .map(|(p, s)| p.1 + s.1)
            .fold(0.0, f64::max);
        let offsets = members
            .iter()
            .zip(&inner)
            .map(|(&m, p)| {
                if group.collapsed {
                    (m, p.0, p.1)
                } else {
                    (m, p.0 + PAD, p.1 + PAD + HEAD)
                }
            })
            .collect();
        let size = if group.collapsed {
            (NODE_W, geometry::NODE_H)
        } else {
            (w + 2.0 * PAD, h + 2.0 * PAD + HEAD)
        };
        items.push((size, offsets, Some(g)));
        tie.push(members.iter().map(|&m| y_of(m)).fold(f64::MAX, f64::min));
    }
    for (i, item) in item_of.iter_mut().enumerate() {
        if *item == usize::MAX {
            *item = items.len();
            items.push((size_of(i), vec![(i, 0.0, 0.0)], None));
            tie.push(y_of(i));
        }
    }
    let mut item_edges: Vec<(usize, usize, usize)> = edges
        .iter()
        .map(|(a, b, p)| (item_of[*a], item_of[*b], *p))
        .filter(|(a, b, _)| a != b)
        .collect();
    item_edges.dedup();
    let sizes: Vec<(f64, f64)> = items.iter().map(|it| it.0).collect();
    let placed = place(&sizes, &item_edges, &tie);

    for ((_, offsets, group), origin) in items.iter().zip(&placed) {
        for &(m, dx, dy) in offsets {
            graph.nodes[m].position = Some(Position {
                x: geometry::snap(origin.0 + dx),
                y: geometry::snap(origin.1 + dy),
            });
        }
        if let (Some(g), true) = (group, offsets.is_empty()) {
            graph.groups[*g].position = Some(Position {
                x: geometry::snap(origin.0),
                y: geometry::snap(origin.1),
            });
        }
    }
}

/// Top-left corner of each box: longest-path columns, rows ordered by the
/// parents' rows (then the output port, so `oui` stays above `non`), each box
/// level with the middle of its parents and never over the box above.
fn place(sizes: &[(f64, f64)], edges: &[(usize, usize, usize)], tie: &[f64]) -> Vec<(f64, f64)> {
    let n = sizes.len();
    let mut preds: Vec<Vec<(usize, usize)>> = vec![vec![]; n];
    let mut succs: Vec<Vec<usize>> = vec![vec![]; n];
    for &(a, b, port) in edges {
        if !succs[a].contains(&b) {
            succs[a].push(b);
            preds[b].push((a, port));
        }
    }
    // Longest-path layering (Kahn); a node stuck in a cycle goes after its
    // already-layered parents.
    let mut layer = vec![0usize; n];
    let mut indegree: Vec<usize> = preds.iter().map(Vec::len).collect();
    let mut queue: Vec<usize> = (0..n).filter(|&i| indegree[i] == 0).collect();
    let mut done = vec![false; n];
    while let Some(i) = queue.pop() {
        done[i] = true;
        for &j in &succs[i] {
            layer[j] = layer[j].max(layer[i] + 1);
            indegree[j] -= 1;
            if indegree[j] == 0 {
                queue.push(j);
            }
        }
    }
    for i in 0..n {
        if !done[i] {
            layer[i] = preds[i]
                .iter()
                .filter(|(p, _)| done[*p])
                .map(|(p, _)| layer[*p] + 1)
                .max()
                .unwrap_or(0);
            done[i] = true;
        }
    }

    let layers = layer.iter().max().map_or(0, |m| m + 1);
    let mut pos = vec![(0.0, 0.0); n];
    let mut rank = vec![0.0f64; n];
    let mut x = 0.0;
    for l in 0..layers {
        let mut members: Vec<(f64, f64, usize)> = (0..n)
            .filter(|&i| layer[i] == l)
            .map(|i| {
                let parents: Vec<f64> = preds[i]
                    .iter()
                    .filter(|(p, _)| layer[*p] < l)
                    .map(|(p, port)| rank[*p] + *port as f64 / 1000.0)
                    .collect();
                let key = if parents.is_empty() {
                    f64::MAX
                } else {
                    parents.iter().sum::<f64>() / parents.len() as f64
                };
                (key, tie[i], i)
            })
            .collect();
        members.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
        let mut cursor = 0.0f64;
        for (r, &(_, _, i)) in members.iter().enumerate() {
            rank[i] = r as f64;
            let parents: Vec<f64> = preds[i]
                .iter()
                .filter(|(p, _)| layer[*p] < l)
                .map(|(p, _)| pos[*p].1 + sizes[*p].1 / 2.0)
                .collect();
            let wanted = if parents.is_empty() {
                cursor
            } else {
                parents.iter().sum::<f64>() / parents.len() as f64 - sizes[i].1 / 2.0
            };
            let top = geometry::snap(wanted.max(cursor));
            pos[i] = (x, top);
            cursor = top + sizes[i].1 + ROW_GAP;
        }
        let width = members
            .iter()
            .map(|&(_, _, i)| sizes[i].0)
            .fold(0.0, f64::max);
        x = geometry::snap(x + width + COL_GAP);
    }
    pos
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::components::flow_editor::groups;
    use crate::components::flow_editor::state::{add_target, make_node, PaletteKind};
    use pnex_core::FlowGroup;

    fn graph_of(ids: &[&str]) -> FlowGraph {
        FlowGraph {
            nodes: ids
                .iter()
                .map(|id| make_node(id, PaletteKind::Debug, Position { x: 0.0, y: 0.0 }))
                .collect(),
            groups: Vec::new(),
        }
    }

    fn pos(g: &FlowGraph, id: &str) -> Position {
        g.nodes
            .iter()
            .find(|n| n.id == id)
            .unwrap()
            .position
            .unwrap()
    }

    fn assert_no_overlap(g: &FlowGraph) {
        for a in &g.nodes {
            for b in &g.nodes {
                let (pa, pb) = (a.position.unwrap(), b.position.unwrap());
                if a.id != b.id {
                    assert!(
                        (pa.x - pb.x).abs() >= NODE_W
                            || (pa.y - pb.y).abs()
                                >= geometry::node_height_for(if pa.y < pb.y { a } else { b }),
                        "{} overlaps {}",
                        a.id,
                        b.id
                    );
                }
            }
        }
    }

    fn assert_left_to_right(g: &FlowGraph) {
        for node in &g.nodes {
            for t in node.outputs.iter().flat_map(|w| &w.targets) {
                assert!(
                    pos(g, t).x > pos(g, &node.id).x,
                    "{} → {t} goes back",
                    node.id
                );
            }
        }
    }

    #[test]
    fn a_long_chain_stays_on_one_straight_line() {
        let ids: Vec<String> = (1..=21).map(|i| format!("n{i}")).collect();
        let refs: Vec<&str> = ids.iter().map(String::as_str).collect();
        let mut g = graph_of(&refs);
        for i in 1..20 {
            add_target(&mut g, &format!("n{i}"), 0, &format!("n{}", i + 1));
        }
        add_target(&mut g, "n1", 0, "n21");
        auto_layout(&mut g);
        // No bands: every node of the chain on the first node's row.
        for i in 2..=20 {
            assert_eq!(pos(&g, &format!("n{i}")).y, pos(&g, "n1").y, "n{i}");
        }
        // The branch shares n2's column, on its own row.
        assert_eq!(pos(&g, "n21").x, pos(&g, "n2").x);
        assert_ne!(pos(&g, "n21").y, pos(&g, "n2").y);
        assert_no_overlap(&g);
        assert_left_to_right(&g);
        // Every position on the 8 px grid.
        assert!(g.nodes.iter().all(|n| {
            let p = n.position.unwrap();
            p.x % 8.0 == 0.0 && p.y % 8.0 == 0.0
        }));
    }

    #[test]
    fn outputs_keep_their_order_from_top_to_bottom() {
        let mut g = graph_of(&["src", "no", "yes"]);
        add_target(&mut g, "src", 1, "no");
        add_target(&mut g, "src", 0, "yes");
        auto_layout(&mut g);
        assert!(pos(&g, "yes").y < pos(&g, "no").y);
    }

    #[test]
    fn a_group_is_placed_as_one_block() {
        let mut g = graph_of(&["a", "b", "c", "d", "e"]);
        add_target(&mut g, "a", 0, "b");
        add_target(&mut g, "b", 0, "c");
        add_target(&mut g, "a", 0, "d");
        add_target(&mut g, "d", 0, "e");
        g.groups.push(FlowGroup {
            id: "g".into(),
            name: "Middle".into(),
            tone: None,
            nodes: vec!["b".into(), "d".into()],
            collapsed: false,
            position: None,
        });
        auto_layout(&mut g);
        assert_no_overlap(&g);
        assert_left_to_right(&g);
        let (x, y, w, h) = groups::frame(&g, &g.groups[0]).unwrap();
        for id in ["a", "c", "e"] {
            let p = pos(&g, id);
            let inside =
                p.x + NODE_W > x && p.x < x + w && p.y + geometry::NODE_H > y && p.y < y + h;
            assert!(!inside, "{id} lies under the group frame");
        }
    }

    #[test]
    fn an_empty_group_gets_a_place_of_its_own() {
        let mut g = graph_of(&["a"]);
        g.groups.push(FlowGroup {
            id: "g".into(),
            name: "Later".into(),
            tone: None,
            nodes: vec![],
            collapsed: false,
            position: None,
        });
        auto_layout(&mut g);
        let (x, y, w, h) = groups::frame(&g, &g.groups[0]).unwrap();
        let p = pos(&g, "a");
        assert!(p.y >= y + h || p.y + geometry::NODE_H <= y || p.x >= x + w || p.x + NODE_W <= x);
    }
}
