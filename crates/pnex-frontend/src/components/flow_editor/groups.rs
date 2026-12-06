//! Node groups (flow-engine.md §3.11, D1113): a named frame around nodes,
//! with no effect on the run. Pure reducers here; the canvas draws them.

use pnex_core::{FlowGraph, FlowGroup, Position};

use super::geometry::{self, NODE_H, NODE_W};

/// Padding between a frame and its nodes.
pub const PAD: f64 = 16.0;
/// Header strip of a frame (name, count, fold button).
pub const HEAD: f64 = 24.0;
/// Frame of a group without nodes.
pub const EMPTY_W: f64 = 240.0;
pub const EMPTY_H: f64 = 120.0;

/// The group a node belongs to.
pub fn group_of<'a>(graph: &'a FlowGraph, node_id: &str) -> Option<&'a FlowGroup> {
    graph
        .groups
        .iter()
        .find(|g| g.nodes.iter().any(|n| n == node_id))
}

/// Bounding box of the members' cards, one member left out.
fn members_box(
    graph: &FlowGraph,
    group: &FlowGroup,
    except: Option<&str>,
) -> Option<(f64, f64, f64, f64)> {
    let boxes: Vec<(f64, f64, f64, f64)> = graph
        .nodes
        .iter()
        .filter(|n| group.nodes.contains(&n.id) && Some(n.id.as_str()) != except)
        .filter_map(|n| {
            let p = n.position?;
            Some((p.x, p.y, p.x + NODE_W, p.y + geometry::node_height_for(n)))
        })
        .collect();
    let first = boxes.first()?;
    Some(boxes.iter().fold(*first, |a, b| {
        (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3))
    }))
}

/// Frame of a group as (x, y, w, h): around its members, one card when
/// folded, at its own place when it has no member yet.
pub fn frame(graph: &FlowGraph, group: &FlowGroup) -> Option<(f64, f64, f64, f64)> {
    frame_without(graph, group, None)
}

fn frame_without(
    graph: &FlowGraph,
    group: &FlowGroup,
    except: Option<&str>,
) -> Option<(f64, f64, f64, f64)> {
    match members_box(graph, group, except) {
        Some((x0, y0, _, _)) if group.collapsed => Some((x0, y0, NODE_W, NODE_H)),
        Some((x0, y0, x1, y1)) => Some((
            x0 - PAD,
            y0 - PAD - HEAD,
            x1 - x0 + 2.0 * PAD,
            y1 - y0 + 2.0 * PAD + HEAD,
        )),
        None if except.is_some() && !group.nodes.is_empty() => None,
        None => group.position.map(|p| (p.x, p.y, EMPTY_W, EMPTY_H)),
    }
}

fn next_id(graph: &FlowGraph) -> String {
    (1..)
        .map(|i| format!("g{i}"))
        .find(|id| graph.groups.iter().all(|g| &g.id != id))
        .unwrap_or_default()
}

/// Adds a group around `nodes` (taken out of their former group), or an empty
/// one at `at`. Returns its id.
pub fn add_group(graph: &mut FlowGraph, name: String, nodes: Vec<String>, at: Position) -> String {
    let id = next_id(graph);
    for g in &mut graph.groups {
        g.nodes.retain(|n| !nodes.contains(n));
    }
    graph.groups.push(FlowGroup {
        id: id.clone(),
        name,
        tone: None,
        nodes,
        collapsed: false,
        position: Some(Position {
            x: geometry::snap(at.x),
            y: geometry::snap(at.y),
        }),
    });
    id
}

/// Quick add: three empty groups side by side, from left to right.
pub fn quick_add(graph: &mut FlowGraph, names: [String; 3], at: Position) {
    for (i, name) in names.into_iter().enumerate() {
        add_group(
            graph,
            name,
            vec![],
            Position {
                x: at.x + i as f64 * (EMPTY_W + 48.0),
                y: at.y,
            },
        );
    }
}

/// Ungroups: the frame goes, its nodes stay where they are.
pub fn remove_group(graph: &mut FlowGraph, id: &str) {
    graph.groups.retain(|g| g.id != id);
}

pub fn update_group(graph: &mut FlowGraph, id: &str, f: impl FnOnce(&mut FlowGroup)) {
    if let Some(g) = graph.groups.iter_mut().find(|g| g.id == id) {
        f(g);
    }
}

/// Moves a whole group: its members and its own place.
pub fn move_group(graph: &mut FlowGraph, id: &str, dx: f64, dy: f64) {
    let Some(group) = graph.groups.iter_mut().find(|g| g.id == id) else {
        return;
    };
    if let Some(p) = &mut group.position {
        p.x += dx;
        p.y += dy;
    }
    let members = group.nodes.clone();
    for node in graph.nodes.iter_mut().filter(|n| members.contains(&n.id)) {
        if let Some(p) = &mut node.position {
            p.x += dx;
            p.y += dy;
        }
    }
}

/// After a node is dropped: it joins the open group whose frame holds its
/// centre, and leaves its group only when its card no longer touches what the
/// other members frame, so a member dragged past the edge stretches the frame.
/// The last member of a group stays in it (the frame follows it).
pub fn settle_node(graph: &mut FlowGraph, node_id: &str) {
    let Some(node) = graph.nodes.iter().find(|n| n.id == node_id) else {
        return;
    };
    let Some(p) = node.position else { return };
    let h = geometry::node_height_for(node);
    let centre = (p.x + NODE_W / 2.0, p.y + h / 2.0);
    let touches = |f: (f64, f64, f64, f64)| {
        p.x <= f.0 + f.2 && p.x + NODE_W >= f.0 && p.y <= f.1 + f.3 && p.y + h >= f.1
    };
    let inside = |f: (f64, f64, f64, f64)| {
        centre.0 >= f.0 && centre.0 <= f.0 + f.2 && centre.1 >= f.1 && centre.1 <= f.1 + f.3
    };
    let current = group_of(graph, node_id).map(|g| g.id.clone());
    let target = graph
        .groups
        .iter()
        .filter(|g| !g.collapsed && Some(&g.id) != current.as_ref())
        .find(|g| frame(graph, g).is_some_and(inside))
        .map(|g| g.id.clone());
    let leaves = current.as_ref().is_some_and(|id| {
        graph
            .groups
            .iter()
            .find(|g| &g.id == id)
            .and_then(|g| frame_without(graph, g, Some(node_id)))
            .is_some_and(|f| !touches(f))
    });
    if target.is_none() && !leaves {
        return;
    }
    for g in &mut graph.groups {
        g.nodes.retain(|n| n != node_id);
        if Some(&g.id) == target.as_ref() {
            g.nodes.push(node_id.to_owned());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::components::flow_editor::state::{make_node, PaletteKind};

    fn graph() -> FlowGraph {
        let at = |x, y| Position { x, y };
        FlowGraph {
            nodes: vec![
                make_node("a", PaletteKind::Debug, at(0.0, 0.0)),
                make_node("b", PaletteKind::Debug, at(0.0, 96.0)),
                make_node("c", PaletteKind::Debug, at(800.0, 0.0)),
            ],
            groups: Vec::new(),
        }
    }

    fn place(g: &mut FlowGraph, id: &str, x: f64, y: f64) {
        g.nodes.iter_mut().find(|n| n.id == id).unwrap().position = Some(Position { x, y });
    }

    #[test]
    fn a_frame_wraps_its_members_with_room_for_the_header() {
        let mut g = graph();
        let id = add_group(
            &mut g,
            "G".into(),
            vec!["a".into(), "b".into()],
            Position { x: 0.0, y: 0.0 },
        );
        let f = frame(&g, &g.groups[0]).unwrap();
        assert_eq!(
            f,
            (
                -PAD,
                -PAD - HEAD,
                NODE_W + 2.0 * PAD,
                96.0 + NODE_H + 2.0 * PAD + HEAD
            )
        );
        update_group(&mut g, &id, |g| g.collapsed = true);
        assert_eq!(frame(&g, &g.groups[0]).unwrap(), (0.0, 0.0, NODE_W, NODE_H));
    }

    #[test]
    fn a_node_dropped_in_a_frame_joins_it_and_leaves_it_when_dropped_away() {
        let mut g = graph();
        add_group(
            &mut g,
            "Empty".into(),
            vec![],
            Position { x: 400.0, y: 400.0 },
        );
        place(&mut g, "c", 420.0, 420.0);
        settle_node(&mut g, "c");
        assert_eq!(g.groups[0].nodes, vec!["c".to_string()]);
        // The last member stays: the frame follows it.
        place(&mut g, "c", 2000.0, 2000.0);
        settle_node(&mut g, "c");
        assert_eq!(g.groups[0].nodes, vec!["c".to_string()]);
        // With another member, a drop far away leaves the group.
        g.groups[0].nodes.push("b".into());
        settle_node(&mut g, "c");
        assert_eq!(g.groups[0].nodes, vec!["b".to_string()]);
    }

    #[test]
    fn a_member_dragged_just_past_the_edge_stretches_the_frame() {
        let mut g = graph();
        add_group(
            &mut g,
            "G".into(),
            vec!["a".into(), "b".into()],
            Position { x: 0.0, y: 0.0 },
        );
        // Its centre leaves the frame of "a", its card still touches it.
        place(&mut g, "b", 0.0, NODE_H + PAD);
        settle_node(&mut g, "b");
        assert_eq!(g.groups[0].nodes, vec!["a".to_string(), "b".to_string()]);
    }

    #[test]
    fn moving_a_group_moves_its_members_only() {
        let mut g = graph();
        let id = add_group(
            &mut g,
            "G".into(),
            vec!["a".into()],
            Position { x: 0.0, y: 0.0 },
        );
        move_group(&mut g, &id, 16.0, 8.0);
        assert_eq!(g.nodes[0].position, Some(Position { x: 16.0, y: 8.0 }));
        assert_eq!(g.nodes[2].position, Some(Position { x: 800.0, y: 0.0 }));
    }

    #[test]
    fn a_node_belongs_to_one_group_and_ungrouping_keeps_it() {
        let mut g = graph();
        add_group(
            &mut g,
            "One".into(),
            vec!["a".into()],
            Position { x: 0.0, y: 0.0 },
        );
        let two = add_group(
            &mut g,
            "Two".into(),
            vec!["a".into()],
            Position { x: 0.0, y: 0.0 },
        );
        assert!(g.groups[0].nodes.is_empty());
        assert!(pnex_core::validate_graph(&g)
            .iter()
            .all(|v| !v.code.starts_with("group_")));
        remove_group(&mut g, &two);
        assert_eq!(g.nodes.len(), 3);
        assert!(group_of(&g, "a").is_none());
    }

    #[test]
    fn quick_add_lays_three_named_groups_side_by_side() {
        let mut g = graph();
        quick_add(
            &mut g,
            ["In".into(), "Work".into(), "Out".into()],
            Position { x: 0.0, y: 0.0 },
        );
        let names: Vec<&str> = g.groups.iter().map(|g| g.name.as_str()).collect();
        assert_eq!(names, ["In", "Work", "Out"]);
        let xs: Vec<f64> = g
            .groups
            .iter()
            .map(|grp| frame(&g, grp).unwrap().0)
            .collect();
        assert!(xs.windows(2).all(|w| w[1] >= w[0] + EMPTY_W));
    }

    #[test]
    fn the_tones_are_the_graph_families() {
        let keys: Vec<&str> = crate::components::graph_style::Family::ALL
            .iter()
            .map(|f| f.key())
            .collect();
        assert_eq!(keys, pnex_core::GROUP_TONES);
    }
}
