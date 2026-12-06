//! Graph of tables or steps: what a pipeline reads and writes, or what a table
//! reads and what reads it. Plain SVG with a layered layout: these graphs are small and
//! read in one direction, which the force view of the case graph does not show. The
//! look is the one of every graph (design-system.md D1111); the steps of a pipeline
//! read from top to bottom, the lineage from left to right (D1114).

use std::collections::BTreeMap;

use dioxus::prelude::*;

use crate::components::editor_shell::palette::IconView;
use crate::components::editor_shell::PaletteIcon;
use crate::components::graph_style::{self, Family};

const NODE_W: f64 = 190.0;
const NODE_H: f64 = 54.0;
const GAP_X: f64 = 70.0;
const GAP_Y: f64 = 20.0;
/// Gap between two layers of the top-to-bottom graph.
const GAP_DOWN: f64 = 40.0;
const TILE: f64 = 28.0;
const NAME_CHARS: usize = 19;

#[derive(Debug, Clone, PartialEq)]
pub struct GraphNode {
    /// Table name: the key of edges and selection.
    pub id: String,
    /// Under the name: rows, or why there are none.
    pub detail: String,
    /// Marked in the alarm colour.
    pub warn: bool,
    /// Icon and family of the node's tile.
    pub icon: (PaletteIcon, Family),
}

/// Icon and family of a pipeline step kind (D936).
pub fn step_icon(kind: &str) -> (PaletteIcon, Family) {
    match kind {
        "enumerate" => (PaletteIcon::Hash, Family::Source),
        "fetch" => (PaletteIcon::Globe, Family::Source),
        "connector" => (PaletteIcon::Database, Family::Source),
        "browse" => (PaletteIcon::Pointer, Family::Source),
        "extract" | "read" => (PaletteIcon::FileText, Family::Transform),
        "unpack" => (PaletteIcon::Layers, Family::Transform),
        "sql" => (PaletteIcon::Braces, Family::Transform),
        "call" => (PaletteIcon::Zap, Family::Action),
        "model" => (PaletteIcon::Sparkles, Family::Ai),
        _ => (PaletteIcon::Database, Family::Data),
    }
}

/// Icon of a Table in the lineage.
pub const TABLE_ICON: (PaletteIcon, Family) = (PaletteIcon::Database, Family::Data);

/// Column of each node: the longest path from a node nothing feeds. A cycle cannot come
/// from a valid document; its nodes stop growing at the node count.
pub fn columns(nodes: &[GraphNode], edges: &[(String, String)]) -> BTreeMap<String, usize> {
    let mut col: BTreeMap<String, usize> = nodes.iter().map(|n| (n.id.clone(), 0)).collect();
    for _ in 0..nodes.len() {
        for (from, to) in edges {
            let next = col.get(from).copied().unwrap_or(0) + 1;
            if next < nodes.len() && col.get(to).is_some_and(|c| *c < next) {
                col.insert(to.clone(), next);
            }
        }
    }
    col
}

/// Top-left corner of each node, and the size of the whole. `down`: one layer per
/// row, from top to bottom; else one layer per column, from left to right.
pub fn layout(
    nodes: &[GraphNode],
    edges: &[(String, String)],
    down: bool,
) -> (BTreeMap<String, (f64, f64)>, (f64, f64)) {
    let col = columns(nodes, edges);
    let mut used: BTreeMap<usize, usize> = BTreeMap::new();
    let mut pos = BTreeMap::new();
    for n in nodes {
        let c = col.get(&n.id).copied().unwrap_or(0);
        let row = used.entry(c).or_default();
        let (layer, place) = (c as f64, *row as f64);
        let p = if down {
            (
                place * (NODE_W + GAP_Y) + GAP_Y,
                layer * (NODE_H + GAP_DOWN) + GAP_Y,
            )
        } else {
            (
                layer * (NODE_W + GAP_X) + GAP_Y,
                place * (NODE_H + GAP_Y) + GAP_Y,
            )
        };
        pos.insert(n.id.clone(), p);
        *row += 1;
    }
    let width = pos.values().map(|p| p.0).fold(0.0, f64::max) + NODE_W + GAP_Y;
    let height = pos.values().map(|p| p.1).fold(0.0, f64::max) + NODE_H + GAP_Y;
    (pos, (width, height))
}

fn short(name: &str) -> String {
    if name.chars().count() > NAME_CHARS {
        let kept: String = name.chars().take(NAME_CHARS - 1).collect();
        format!("{kept}…")
    } else {
        name.to_string()
    }
}

#[component]
pub fn TableGraph(
    nodes: Vec<GraphNode>,
    edges: Vec<(String, String)>,
    #[props(default)] selected: Option<String>,
    /// Top to bottom (the steps of a pipeline, D1114).
    #[props(default)]
    down: bool,
    on_select: EventHandler<String>,
) -> Element {
    let (pos, (width, height)) = layout(&nodes, &edges, down);
    let lines: Vec<(String, String)> = edges
        .iter()
        .filter_map(|(a, b)| {
            let from = pos.get(a)?;
            let to = pos.get(b)?;
            let d = if down {
                graph_style::link_v(
                    (from.0 + NODE_W / 2.0, from.1 + NODE_H),
                    (to.0 + NODE_W / 2.0, to.1),
                )
            } else {
                graph_style::link_h(
                    (from.0 + NODE_W, from.1 + NODE_H / 2.0),
                    (to.0, to.1 + NODE_H / 2.0),
                )
            };
            Some((format!("{a}>{b}"), d))
        })
        .collect();
    rsx! {
        svg {
            class: "max-w-none",
            width: "{width}",
            height: "{height}",
            view_box: "0 0 {width} {height}",
            "data-testid": "table-graph",
            for (key, d) in lines {
                path {
                    key: "{key}",
                    d,
                    fill: "none",
                    stroke: graph_style::LINK_STROKE,
                    stroke_width: "1.5",
                }
            }
            for n in nodes {
                {
                    let (x, y) = pos.get(&n.id).copied().unwrap_or_default();
                    let active = selected.as_deref() == Some(n.id.as_str());
                    let stroke = if active {
                        graph_style::LINK_ACTIVE
                    } else {
                        graph_style::NODE_STROKE
                    };
                    let detail_class = if n.warn { "fill-alarm" } else { "fill-slate" };
                    let (icon, family) = n.icon;
                    let tile_y = y + (NODE_H - TILE) / 2.0;
                    let click = n.id.clone();
                    let key = n.id.clone();
                    rsx! {
                        g {
                            key: "{n.id}",
                            class: "cursor-pointer",
                            role: "button",
                            tabindex: "0",
                            "aria-label": "{n.id}",
                            "data-testid": "table-node-{n.id}",
                            onclick: move |_| on_select.call(click.clone()),
                            onkeydown: move |e: KeyboardEvent| {
                                if e.key() == Key::Named(NamedKey::Enter) {
                                    on_select.call(key.clone());
                                }
                            },
                            rect {
                                x: "{x}",
                                y: "{y}",
                                width: "{NODE_W}",
                                height: "{NODE_H}",
                                rx: "{graph_style::NODE_RADIUS}",
                                fill: graph_style::NODE_FILL,
                                stroke,
                                stroke_width: if active { "2" } else { "1" },
                            }
                            rect {
                                x: "{x + 10.0}",
                                y: "{tile_y}",
                                width: "{TILE}",
                                height: "{TILE}",
                                rx: "5",
                                fill: family.soft(),
                            }
                            g {
                                transform: "translate({x + 16.0} {tile_y + 6.0})",
                                style: "color: {family.color()}",
                                IconView { icon, class: "h-4 w-4".to_string() }
                            }
                            text {
                                x: "{x + 48.0}",
                                y: "{y + 23.0}",
                                font_size: "12",
                                font_weight: "600",
                                class: "fill-ink",
                                "{short(&n.id)}"
                                title { "{n.id}" }
                            }
                            text {
                                x: "{x + 48.0}",
                                y: "{y + 39.0}",
                                font_size: "11",
                                class: "{detail_class}",
                                "{n.detail}"
                            }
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

    fn node(id: &str) -> GraphNode {
        GraphNode {
            id: id.into(),
            detail: String::new(),
            warn: false,
            icon: TABLE_ICON,
        }
    }

    fn edge(a: &str, b: &str) -> (String, String) {
        (a.into(), b.into())
    }

    #[test]
    fn a_node_sits_after_its_longest_input() {
        let nodes = [node("a"), node("b"), node("c"), node("d")];
        // `d` reads `a` directly and through `b` and `c`.
        let edges = [
            edge("a", "b"),
            edge("b", "c"),
            edge("c", "d"),
            edge("a", "d"),
        ];
        let col = columns(&nodes, &edges);
        assert_eq!(col["a"], 0);
        assert_eq!(col["c"], 2);
        assert_eq!(col["d"], 3);
    }

    #[test]
    fn nodes_of_a_column_do_not_overlap_and_the_frame_holds_them() {
        let nodes = [node("a"), node("b"), node("c")];
        let edges = [edge("a", "c"), edge("b", "c")];
        let (pos, (w, h)) = layout(&nodes, &edges, false);
        assert_eq!(pos["a"].0, pos["b"].0);
        assert!(pos["b"].1 >= pos["a"].1 + NODE_H);
        assert!(pos["c"].0 + NODE_W <= w);
        assert!(pos["b"].1 + NODE_H <= h);
    }

    #[test]
    fn the_steps_read_from_top_to_bottom() {
        let nodes = [node("a"), node("b"), node("c")];
        let edges = [edge("a", "b"), edge("a", "c")];
        let (pos, (w, h)) = layout(&nodes, &edges, true);
        assert!(pos["b"].1 >= pos["a"].1 + NODE_H);
        assert_eq!(pos["b"].1, pos["c"].1);
        assert!(pos["c"].0 >= pos["b"].0 + NODE_W);
        assert!(pos["c"].0 + NODE_W <= w && pos["c"].1 + NODE_H <= h);
    }

    #[test]
    fn every_step_kind_has_its_own_tile() {
        // Unknown kinds fall back to the Table tile; known ones never do,
        // except `write`, which makes a Table.
        for kind in [
            "enumerate",
            "fetch",
            "connector",
            "browse",
            "extract",
            "read",
            "unpack",
            "sql",
            "call",
            "model",
        ] {
            assert_ne!(step_icon(kind), TABLE_ICON, "{kind}");
        }
        assert_eq!(step_icon("write"), TABLE_ICON);
    }

    #[test]
    fn a_cycle_does_not_hang_the_layout() {
        let nodes = [node("a"), node("b")];
        let col = columns(&nodes, &[edge("a", "b"), edge("b", "a")]);
        assert!(col.values().all(|c| *c < 2));
    }
}
