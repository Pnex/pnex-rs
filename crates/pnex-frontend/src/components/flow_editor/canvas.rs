//! SVG rendering + gestures of the flow editor canvas.
//!
//! Palette (adding nodes) and Canvas (SVG without `view_box`: user
//! unit = 1 CSS px, see `geometry.rs`). The `move`/`up` handlers
//! live on the SVG root — reliable when the pointer leaves the node — and a
//! `pointerleave` cancels any gesture whose `pointerup` got lost.

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::{FlowNode, FlowNodeKind, Position};

use super::debug;
use super::geometry;
use super::groups;
use super::state::{self, PaletteKind};
use super::{EditorCx, Interaction};
use crate::components::editor_shell::palette::IconView;
use crate::components::editor_shell::{PaletteIcon, PaletteItem};
use crate::components::graph_style::{self, Family};

mod gestures;
mod palette;
mod pinch;

use gestures::*;
pub(crate) use palette::*;
/// Resolved wire segment: (source, source port, target, start anchor, end
/// anchor, targeted input row) — anchors are in graph coordinates; the row
/// label is non-empty for input-annotated wires (device-write pin rows,
/// function input rows), which the cut callback needs to remove the right
/// annotation.
type WireSeg = (String, usize, String, (f64, f64), (f64, f64), String);

/// The canvas: grid, wires (double hit+visible path), nodes, temporary
/// wiring wire. WITHOUT `view_box` — 1 unit = 1 CSS px.
#[component]
pub(crate) fn Canvas(
    mut cx: EditorCx,
    on_cut_wire: Callback<(String, usize, String, String)>,
) -> Element {
    let graph = cx.graph.cloned();
    let pan = cx.pan.cloned();
    let zoom = cx.zoom.cloned();
    let interaction = cx.interaction.cloned();
    pinch::use_pinch_zoom(cx);
    crate::components::dom_rect::use_rect_tracker("flow-canvas");

    // Frame every node once the graph is loaded (O51): a saved layout can
    // start outside the visible area.
    let mut fitted = use_signal(|| false);
    use_effect(move || {
        let has_nodes = !cx.graph.read().nodes.is_empty();
        if has_nodes && !*fitted.peek() && fit_to_nodes(cx) {
            fitted.set(true);
        }
    });

    // Nodes in violation (save validation + pin/device staleness) —
    // a wire is red as soon as one of its ends is.
    let violation_nodes: std::collections::HashSet<String> = cx
        .violations
        .read()
        .iter()
        .filter_map(|v| v.node_id.clone())
        .chain(cx.stale.read().iter().filter_map(|v| v.node_id.clone()))
        .collect();

    // Resolved wires: the start anchor follows the source's multi-port
    // layout (device-read). A wire into a device-write is drawn from the
    // target's input annotation when one exists (one per targeted pin row —
    // the row is chosen at drop); a wire without annotation (drawn before
    // its target row was chosen) uses the nearest row.
    let mut wires: Vec<WireSeg> = Vec::new();
    for node in &graph.nodes {
        let Some(pos) = node.position else { continue };
        let out_count = state::output_count_of(node);
        let src_h = geometry::node_height_for(node);
        for wiring in &node.outputs {
            for target_id in &wiring.targets {
                let Some(target) = graph.nodes.iter().find(|n| &n.id == target_id) else {
                    continue;
                };
                let annotated = target.inputs.iter().any(|w| {
                    w.from == node.id
                        && w.from_port == wiring.port
                        && geometry::input_row_labels(target)
                            .iter()
                            .any(|l| l == &w.pin)
                });
                if annotated {
                    continue; // drawn from the target's inputs below
                }
                let Some(target_pos) = target.position else {
                    continue;
                };
                let (sx, sy) = geometry::port_out_at(pos, wiring.port, out_count, src_h);
                wires.push((
                    node.id.clone(),
                    wiring.port,
                    target_id.clone(),
                    (sx, sy),
                    geometry::plain_wire_landing(
                        target_pos,
                        target,
                        geometry::node_height_for(target),
                        sy,
                    ),
                    String::new(),
                ));
            }
        }
    }
    // Input-annotated wires: one per targeted row (device-write pins,
    // function inputs). Stale annotations (row gone since) are skipped.
    for node in &graph.nodes {
        if node.inputs.is_empty() {
            continue;
        }
        let Some(pos) = node.position else { continue };
        let target_h = geometry::node_height_for(node);
        let labels = geometry::input_row_labels(node);
        let rows = geometry::input_anchor_rows(node, target_h);
        for annotation in &node.inputs {
            let Some(source) = graph.nodes.iter().find(|n| n.id == annotation.from) else {
                continue;
            };
            let Some(src_pos) = source.position else {
                continue;
            };
            let Some(row_index) = labels.iter().position(|p| p == &annotation.pin) else {
                continue; // stale annotation (row gone since)
            };
            let Some(&row_y) = rows.get(row_index) else {
                continue;
            };
            let (sx, sy) = geometry::port_out_at(
                src_pos,
                annotation.from_port,
                state::output_count_of(source),
                geometry::node_height_for(source),
            );
            wires.push((
                annotation.from.clone(),
                annotation.from_port,
                node.id.clone(),
                (sx, sy),
                (pos.x, pos.y + row_y),
                annotation.pin.clone(),
            ));
        }
    }

    // Node groups (D1113): a folded group hides its members, and their wires
    // enter and leave by its block.
    let mut hidden: std::collections::HashMap<String, (f64, f64, String)> =
        std::collections::HashMap::new();
    let mut group_views: Vec<GroupView> = Vec::new();
    for group in &graph.groups {
        let Some(frame) = groups::frame(&graph, group) else {
            continue;
        };
        if group.collapsed {
            for id in &group.nodes {
                hidden.insert(id.clone(), (frame.0, frame.1, group.id.clone()));
            }
        }
        group_views.push(GroupView {
            id: group.id.clone(),
            name: group.name.clone(),
            count: group.nodes.len(),
            collapsed: group.collapsed,
            family: group
                .tone
                .as_deref()
                .and_then(Family::from_key)
                .unwrap_or(Family::Display),
            frame,
        });
    }
    let block_mid = geometry::NODE_H / 2.0;
    let wires: Vec<WireSeg> = wires
        .into_iter()
        .filter_map(|mut w| {
            let (from, to) = (hidden.get(&w.0), hidden.get(&w.2));
            if let (Some(a), Some(b)) = (from, to) {
                if a.2 == b.2 {
                    return None;
                }
            }
            if let Some((x, y, _)) = from {
                w.3 = (x + geometry::NODE_W, y + block_mid);
            }
            if let Some((x, y, _)) = to {
                w.4 = (*x, y + block_mid);
            }
            Some(w)
        })
        .collect();

    // Data type of every wire, shown on hover (D1111: the wire stays neutral).
    let wire_kinds: Vec<super::wire_types::DataType> = wires
        .iter()
        .map(|(source_id, port, ..)| super::wire_types::output_type(&graph, source_id, *port))
        .collect();

    // Temporary wire during wiring — origin = output anchor
    // (direct wiring) or input anchor (reverse). Precomputed outside rsx (no
    // `let` in rsx).
    let temp_wire: Option<((f64, f64), (f64, f64))> = match &interaction {
        Interaction::Wiring {
            from_id,
            port,
            cursor,
            reverse,
            pin,
            ..
        } => Some((
            if *reverse {
                temp_input_origin(&graph, from_id, pin.as_deref())
            } else {
                temp_origin(&graph, from_id, *port)
            },
            *cursor,
        )),
        _ => None,
    };

    rsx! {
        div { class: "relative h-full w-full bg-ground overflow-hidden select-none",
            svg {
                id: "flow-canvas",
                // `touch-none`: the browser must not claim touches for its
                // own scroll / zoom — it fired `pointercancel` after a few
                // millimetres and a one-finger pan or drag stopped dead.
                class: "absolute inset-0 w-full h-full touch-none outline-none",
                tabindex: "0",
                // No native text selection on the canvas: a node drag must
                // never highlight the labels it sweeps over (all gestures
                // are handled by the pointer events below — the browser
                // default only ever selects text here).
                onmousedown: move |event: MouseEvent| event.prevent_default(),
                onpointerdown: move |event| canvas_pointer_down(event, cx),
                onpointermove: move |event| canvas_pointer_move(event, cx),
                onpointerup: move |_event| canvas_pointer_up(cx),
                onpointerleave: move |_| {
                    // Orphan gesture (pointerup outside the canvas): cancel.
                    end_gesture(cx);
                },
                onwheel: move |event| canvas_wheel(event, cx),
                onkeydown: move |event| {
                    // Escape: deselect (the inspector collapses with it).
                    if event.key() == Key::Named(NamedKey::Escape) {
                        cx.selected_node.set(None);
                        cx.selected_group.set(None);
                        return;
                    }
                    let is_delete = matches!(
                        event.key(),
                        Key::Named(NamedKey::Delete | NamedKey::Backspace)
                    );
                    if !is_delete {
                        return;
                    }
                    if let Some(id) = cx.selected_node.cloned() {
                        cx.update_graph(|graph| state::remove_node(graph, &id));
                        cx.selected_node.set(None);
                    } else if let Some(id) = cx.selected_group.cloned() {
                        // Ungroups: the nodes stay.
                        cx.update_graph(|graph| groups::remove_group(graph, &id));
                        cx.selected_group.set(None);
                    }
                },
                defs {
                    pattern {
                        id: "flow-grid",
                        width: "16",
                        height: "16",
                        "patternUnits": "userSpaceOnUse",
                        circle {
                            cx: "1",
                            cy: "1",
                            r: "1",
                            fill: "var(--color-line-strong)",
                        }
                    }
                }
                // Wires — first the hit layer (transparent, wide),
                // then the visible layer.
                rect {
                    x: "0",
                    y: "0",
                    width: "100%",
                    height: "100%",
                    fill: "url(#flow-grid)",
                }
                g { transform: "translate({pan.0} {pan.1}) scale({zoom})",
                    for view in group_views {
                        GroupFrame { key: "group-{view.id}", view, cx }
                    }
                    for (wire_index, ((source_id, port, target_id, a, b, pin), kind)) in wires.clone().into_iter().zip(wire_kinds).enumerate() {
                        path {
                            // Index in the key: duplicated annotations
                            // (rename into a duplicate, graph transiently
                            // invalid — validation flags it) must
                            // never panic the render ("keyed siblings").
                            key: "hit-{wire_index}-{source_id}-{port}-{target_id}-{pin}",
                            d: graph_style::link_h(a, b),
                            fill: "none",
                            stroke: "transparent",
                            "stroke-width": "12",
                            "pointer-events": "stroke",
                            onpointerdown: move |event| {
                                event.stop_propagation();
                                on_cut_wire.call((source_id.clone(), port, target_id.clone(), pin.clone()));
                            },
                            if kind != super::wire_types::DataType::Any {
                                title { {kind.label()} }
                            }
                        }
                    }
                    for (wire_index, (source_id, port, target_id, a, b, pin)) in wires.into_iter().enumerate() {
                        path {
                            key: "wire-{wire_index}-{source_id}-{port}-{target_id}-{pin}",
                            d: graph_style::link_h(a, b),
                            fill: "none",
                            // Red wire when one end carries a
                            // violation (invalid graph or pin/device
                            // staleness — the broken link stands out).
                            stroke:
                            if violation_nodes.contains(&source_id) || violation_nodes.contains(&target_id) {
                                geometry::VIOLATION_STROKE
                            } else {
                                graph_style::LINK_STROKE
                            },
                            "stroke-width": "1.5",
                            "stroke-linecap": "round",
                            "pointer-events": "none",
                        }
                    }
                    // Temporary wire during wiring — born on the output
                    // anchor (direct wiring) or the input anchor (reverse).
                    // Precomputed outside rsx (no `let` in rsx).
                    if let Some((origin, cursor)) = temp_wire {
                        path {
                            d: graph_style::link_h(origin, cursor),
                            fill: "none",
                            stroke: graph_style::LINK_ACTIVE,
                            "stroke-width": "2",
                            "stroke-dasharray": "6 4",
                            "pointer-events": "none",
                        }
                    }
                    for node in graph.nodes.iter().filter(|n| !hidden.contains_key(&n.id)) {
                        CanvasNode { key: "{node.id}", node: node.clone(), cx }
                    }
                }
            }
            div { class: "absolute bottom-3 left-3 z-10 flex gap-2",
                button {
                    class: crate::components::ui::BTN_SECONDARY_SM,
                    r#type: "button",
                    title: t!("flows-fit-view-help"),
                    onclick: move |_| {
                        fit_to_nodes(cx);
                    },
                    crate::components::icons::Maximize { class: "h-4 w-4" }
                    {t!("flows-fit-view")}
                }
                button {
                    class: crate::components::ui::BTN_SECONDARY_SM,
                    r#type: "button",
                    title: t!("flows-auto-layout-help"),
                    onclick: move |_| {
                        cx.update_graph(super::layout::auto_layout);
                        fit_to_nodes(cx);
                    },
                    crate::components::icons::Workflow { class: "h-4 w-4" }
                    {t!("flows-auto-layout")}
                }
                button {
                    class: crate::components::ui::BTN_SECONDARY_SM,
                    r#type: "button",
                    title: t!("flows-group-add-help"),
                    onclick: move |_| add_group_here(cx),
                    crate::components::icons::SquareDashed { class: "h-4 w-4" }
                    {t!("flows-group-add")}
                }
                button {
                    class: crate::components::ui::BTN_SECONDARY_SM,
                    r#type: "button",
                    title: t!("flows-group-quick-add-help"),
                    onclick: move |_| {
                        let at = view_spot(cx);
                        let names = [
                            t!("flows-group-inputs"),
                            t!("flows-group-processing"),
                            t!("flows-group-outputs"),
                        ];
                        cx.update_graph(move |graph| groups::quick_add(graph, names, at));
                    },
                    crate::components::icons::Columns3 { class: "h-4 w-4" }
                    {t!("flows-group-quick-add")}
                }
            }
        }
    }
}

/// A node group as the canvas draws it.
#[derive(Clone, PartialEq)]
struct GroupView {
    id: String,
    name: String,
    count: usize,
    collapsed: bool,
    family: Family,
    frame: (f64, f64, f64, f64),
}

/// Top-left of the visible area, in graph coords, where new groups go.
fn view_spot(cx: EditorCx) -> Position {
    let (pan, zoom) = (cx.pan.cloned(), cx.zoom.cloned());
    Position {
        x: (48.0 - pan.0) / zoom,
        y: (48.0 - pan.1) / zoom,
    }
}

/// « Group »: a frame around the selected node, else an empty one.
fn add_group_here(mut cx: EditorCx) {
    let selected = cx.selected_node.cloned();
    let at = view_spot(cx);
    let name = t!("flows-group-default-name");
    let mut id = String::new();
    cx.update_graph(|graph| {
        id = groups::add_group(graph, name, selected.into_iter().collect(), at);
    });
    cx.selected_node.set(None);
    cx.selected_group.set(Some(id));
}

/// Frame of a node group (D1113): a tinted area with a header, or one block
/// when folded. Grab it to move the group; the chevron folds it.
#[component]
fn GroupFrame(mut cx: EditorCx, view: GroupView) -> Element {
    let (x, y, w, h) = view.frame;
    let selected = cx.selected_group.read().as_deref() == Some(view.id.as_str());
    let stroke = if selected {
        graph_style::LINK_ACTIVE
    } else {
        view.family.color()
    };
    let stroke_w = if selected { "1.5" } else { "1" };
    let width = if view.collapsed { geometry::NODE_W } else { w };
    // Room for the chevron (and the tile when folded).
    let text_x = if view.collapsed {
        8.0 + geometry::TILE + 8.0
    } else {
        12.0
    };
    let max_chars = ((width - text_x - 32.0) / 6.6).max(1.0) as usize;
    let name = if view.name.chars().count() > max_chars {
        format!(
            "{}…",
            view.name
                .chars()
                .take(max_chars.saturating_sub(1))
                .collect::<String>()
        )
    } else {
        view.name.clone()
    };
    let count = t!("flows-group-count", count: view.count);
    let name_w = name.chars().count() as f64 * 6.6;
    let chevron_y = if view.collapsed {
        (geometry::NODE_H - 16.0) / 2.0
    } else {
        4.0
    };
    let (id_move, id_fold) = (view.id.clone(), view.id.clone());
    let collapsed = view.collapsed;
    rsx! {
        g {
            transform: "translate({x} {y})",
            onpointerdown: move |event| {
                event.stop_propagation();
                let Some(rect) = geometry::canvas_rect() else {
                    return;
                };
                let last = geometry::to_graph(
                    client_of(&event),
                    rect,
                    cx.pan.cloned(),
                    cx.zoom.cloned(),
                );
                cx.selected_node.set(None);
                cx.selected_group.set(Some(id_move.clone()));
                cx.interaction
                    .set(Interaction::MovingGroup {
                        id: id_move.clone(),
                        last,
                    });
            },
            title { "{view.name}" }
            if collapsed {
                rect {
                    width: "{geometry::NODE_W}",
                    height: "{geometry::NODE_H}",
                    rx: "{graph_style::NODE_RADIUS}",
                    fill: graph_style::NODE_FILL,
                    stroke,
                    "stroke-width": stroke_w,
                    style: "cursor: grab",
                }
                rect {
                    x: "8",
                    y: "{(geometry::NODE_H - geometry::TILE) / 2.0}",
                    width: "{geometry::TILE}",
                    height: "{geometry::TILE}",
                    rx: "5",
                    fill: view.family.soft(),
                    "pointer-events": "none",
                }
                // Sized by attributes: see the node icon in `CanvasNode`.
                svg {
                    x: "14",
                    y: "{(geometry::NODE_H - geometry::TILE) / 2.0 + 6.0}",
                    width: "16",
                    height: "16",
                    style: "color: {view.family.color()}",
                    "pointer-events": "none",
                    crate::components::icons::SquareDashed { class: "h-4 w-4" }
                }
                text {
                    x: "{text_x}",
                    y: "{geometry::NODE_H / 2.0 - 3.0}",
                    "font-size": "12",
                    "font-weight": "600",
                    fill: "var(--color-gray-800)",
                    "pointer-events": "none",
                    {name}
                }
                text {
                    x: "{text_x}",
                    y: "{geometry::NODE_H / 2.0 + 11.0}",
                    "font-size": "10",
                    fill: "var(--color-gray-500)",
                    "pointer-events": "none",
                    {count}
                }
            } else {
                rect {
                    width: "{w}",
                    height: "{h}",
                    rx: "8",
                    fill: view.family.soft(),
                    "fill-opacity": "0.5",
                    stroke,
                    "stroke-opacity": if selected { "1" } else { "0.5" },
                    "stroke-width": stroke_w,
                    style: "cursor: grab",
                }
                text {
                    x: "{text_x}",
                    y: "17",
                    "font-size": "12",
                    "font-weight": "600",
                    fill: view.family.color(),
                    "pointer-events": "none",
                    {name}
                }
                text {
                    x: "{text_x + name_w + 8.0}",
                    y: "17",
                    "font-size": "11",
                    fill: "var(--color-gray-500)",
                    "pointer-events": "none",
                    {count}
                }
            }
            g {
                transform: "translate({width - 24.0} {chevron_y})",
                style: "color: var(--color-gray-500); cursor: pointer",
                onpointerdown: move |event| {
                    event.stop_propagation();
                    cx.update_graph(|graph| {
                        groups::update_group(graph, &id_fold, |g| g.collapsed = !g.collapsed)
                    });
                },
                title { {if collapsed { t!("flows-group-expand") } else { t!("flows-group-collapse") }} }
                rect { width: "16", height: "16", fill: "transparent" }
                // Sized by attributes: see the node icon in `CanvasNode`.
                svg { width: "16", height: "16",
                    if collapsed {
                        crate::components::icons::ChevronRight { class: "h-4 w-4" }
                    } else {
                        crate::components::icons::ChevronDown { class: "h-4 w-4" }
                    }
                }
            }
        }
    }
}

/// Pans and zooms the canvas onto every node; `false` when there is nothing
/// to frame or the canvas is not measured yet.
fn fit_to_nodes(mut cx: EditorCx) -> bool {
    let Some(rect) = geometry::canvas_rect() else {
        return false;
    };
    let Some((pan, zoom)) = geometry::fit_view(&cx.graph.peek().nodes, rect.2, rect.3) else {
        return false;
    };
    cx.pan.set(pan);
    cx.zoom.set(zoom);
    true
}

/// A graph node: coloured rectangle, label, ports. `pointerdown`
/// selects and starts the drag; the output port starts wiring.
#[component]
fn CanvasNode(mut cx: EditorCx, node: FlowNode) -> Element {
    let Some(pos) = node.position else {
        return rsx! {};
    };
    let selected = cx.selected_node.cloned().as_deref() == Some(node.id.as_str());
    let has_violation = cx
        .violations
        .read()
        .iter()
        .chain(cx.stale.read().iter())
        .any(|v| v.node_id.as_deref() == Some(node.id.as_str()));

    let (kind_label, _) = match &node.kind {
        pnex_core::FlowNodeKind::Inject { .. } => kind_labels(PaletteKind::Inject),
        pnex_core::FlowNodeKind::Value { .. } => kind_labels(PaletteKind::Value),
        pnex_core::FlowNodeKind::DeviceRead { .. } => kind_labels(PaletteKind::DeviceRead),
        pnex_core::FlowNodeKind::DeviceWrite { .. } => kind_labels(PaletteKind::DeviceWrite),
        pnex_core::FlowNodeKind::Calc { .. } => kind_labels(PaletteKind::Calc),
        pnex_core::FlowNodeKind::Metric { .. } => kind_labels(PaletteKind::Metric),
        pnex_core::FlowNodeKind::CoolProp { .. } => kind_labels(PaletteKind::CoolProp),
        pnex_core::FlowNodeKind::Display { .. } => kind_labels(PaletteKind::Display),
        pnex_core::FlowNodeKind::RegTtHeat { .. } => kind_labels(PaletteKind::RegTtHeat),
        pnex_core::FlowNodeKind::RegTtCool { .. } => kind_labels(PaletteKind::RegTtCool),
        pnex_core::FlowNodeKind::RegPid { .. } => kind_labels(PaletteKind::RegPid),
        pnex_core::FlowNodeKind::PnexNotify { .. } => kind_labels(PaletteKind::PnexNotify),
        pnex_core::FlowNodeKind::NamedRequest { .. } => kind_labels(PaletteKind::NamedRequest),
        pnex_core::FlowNodeKind::OutpostRead { .. } => kind_labels(PaletteKind::OutpostRead),
        pnex_core::FlowNodeKind::ApiIn { .. } => kind_labels(PaletteKind::ApiIn),
        pnex_core::FlowNodeKind::ApiOut { .. } => kind_labels(PaletteKind::ApiOut),
        pnex_core::FlowNodeKind::PnexFunction { .. } => kind_labels(PaletteKind::Function),
        pnex_core::FlowNodeKind::JsonSplit { .. } => kind_labels(PaletteKind::JsonSplit),
        pnex_core::FlowNodeKind::JsonMerge { .. } => kind_labels(PaletteKind::JsonMerge),
        pnex_core::FlowNodeKind::CameraSource { .. } => kind_labels(PaletteKind::CameraSource),
        pnex_core::FlowNodeKind::MediaSource { .. } => kind_labels(PaletteKind::MediaSource),
        pnex_core::FlowNodeKind::TopicClassify { .. } => kind_labels(PaletteKind::TopicClassify),
        pnex_core::FlowNodeKind::RangeUpsert { .. } => kind_labels(PaletteKind::RangeUpsert),
        pnex_core::FlowNodeKind::VideoRecord { .. } => kind_labels(PaletteKind::VideoRecord),
        pnex_core::FlowNodeKind::VisionDetect { .. } => kind_labels(PaletteKind::VisionDetect),
        pnex_core::FlowNodeKind::VisionTrack { .. } => kind_labels(PaletteKind::VisionTrack),
        pnex_core::FlowNodeKind::VisionZone { .. } => kind_labels(PaletteKind::VisionZone),
        pnex_core::FlowNodeKind::VisionCaption { .. } => kind_labels(PaletteKind::VisionCaption),
        pnex_core::FlowNodeKind::MediaFuse { .. } => kind_labels(PaletteKind::MediaFuse),
        pnex_core::FlowNodeKind::LlmText { .. } => kind_labels(PaletteKind::LlmText),
        pnex_core::FlowNodeKind::PageWrite { .. } => kind_labels(PaletteKind::PageWrite),
        pnex_core::FlowNodeKind::PagePdf { .. } => kind_labels(PaletteKind::PagePdf),
        pnex_core::FlowNodeKind::TextDecide { .. } => kind_labels(PaletteKind::TextDecide),
        pnex_core::FlowNodeKind::EventLog { .. } => kind_labels(PaletteKind::EventLog),
        pnex_core::FlowNodeKind::MemoryWrite { .. } => kind_labels(PaletteKind::MemoryWrite),
        pnex_core::FlowNodeKind::MemoryRead { .. } => kind_labels(PaletteKind::MemoryRead),
        pnex_core::FlowNodeKind::ControlSource { .. } => kind_labels(PaletteKind::ControlSource),
        pnex_core::FlowNodeKind::ActionTrigger { .. } => kind_labels(PaletteKind::ActionTrigger),
        pnex_core::FlowNodeKind::DatasetTrigger { .. } => kind_labels(PaletteKind::DatasetTrigger),
        pnex_core::FlowNodeKind::TableConsumer { .. } => kind_labels(PaletteKind::TableConsumer),
        pnex_core::FlowNodeKind::PipelineTrigger { .. } => {
            kind_labels(PaletteKind::PipelineTrigger)
        }
        pnex_core::FlowNodeKind::OntologyTrigger { .. } => {
            kind_labels(PaletteKind::OntologyTrigger)
        }
        pnex_core::FlowNodeKind::AgentRun { .. } => kind_labels(PaletteKind::AgentRun),
        pnex_core::FlowNodeKind::PipelineAsk { .. } => kind_labels(PaletteKind::PipelineAsk),
        pnex_core::FlowNodeKind::AgentRunFinished { .. } => {
            kind_labels(PaletteKind::AgentRunFinished)
        }
        pnex_core::FlowNodeKind::MailReceived { .. } => kind_labels(PaletteKind::MailReceived),
        pnex_core::FlowNodeKind::OntologyQuery { .. } => kind_labels(PaletteKind::OntologyQuery),
        pnex_core::FlowNodeKind::OntologyAggregate { .. } => {
            kind_labels(PaletteKind::OntologyAggregate)
        }
        pnex_core::FlowNodeKind::OntologyOutboxRead { .. } => kind_labels(PaletteKind::OutboxRead),
        pnex_core::FlowNodeKind::OntologyOutboxAck { .. } => kind_labels(PaletteKind::OutboxAck),
        pnex_core::FlowNodeKind::ObjectUpsert { .. } => kind_labels(PaletteKind::ObjectUpsert),
        pnex_core::FlowNodeKind::LinkUpsert { .. } => kind_labels(PaletteKind::LinkUpsert),
        pnex_core::FlowNodeKind::CaseDetection { .. } => kind_labels(PaletteKind::CaseDetection),
        pnex_core::FlowNodeKind::IdentityMatch { .. } => kind_labels(PaletteKind::IdentityMatch),
        pnex_core::FlowNodeKind::CheckRecord { .. } => kind_labels(PaletteKind::CheckRecord),
        pnex_core::FlowNodeKind::DocumentText { .. } => kind_labels(PaletteKind::DocumentText),
        pnex_core::FlowNodeKind::GeoGeocode { .. } => kind_labels(PaletteKind::GeoGeocode),
        pnex_core::FlowNodeKind::SheetWrite { .. } => kind_labels(PaletteKind::SheetWrite),
        pnex_core::FlowNodeKind::WebSearch { .. } => kind_labels(PaletteKind::WebSearch),
        pnex_core::FlowNodeKind::MailSend { .. } => kind_labels(PaletteKind::MailSend),
        pnex_core::FlowNodeKind::OrgResolve { .. } => kind_labels(PaletteKind::OrgResolve),
        pnex_core::FlowNodeKind::WebVisit { .. } => kind_labels(PaletteKind::WebVisit),
        pnex_core::FlowNodeKind::SiteCrawl { .. } => kind_labels(PaletteKind::SiteCrawl),
        pnex_core::FlowNodeKind::Weather { .. } => kind_labels(PaletteKind::Weather),
        pnex_core::FlowNodeKind::Anomaly { .. } => kind_labels(PaletteKind::Anomaly),
        pnex_core::FlowNodeKind::Forecast { .. } => kind_labels(PaletteKind::Forecast),
        pnex_core::FlowNodeKind::Debug { .. } => kind_labels(PaletteKind::Debug),
    };

    // One identity for every graph (D1111): neutral card, the family tone
    // only on the icon tile, the state on the border.
    let palette_kind = kind_of(&node.kind);
    let (kind_glyph, _) = kind_icon(palette_kind);
    let family = kind_family(palette_kind);
    let (stroke, stroke_w) = if has_violation {
        (geometry::VIOLATION_STROKE, "2")
    } else if selected {
        (graph_style::LINK_ACTIVE, "2")
    } else {
        (graph_style::NODE_STROKE, "1")
    };

    // Displayed label: node name, else the kind label.
    let title = node.name.clone().unwrap_or_else(|| kind_label.clone());
    // Subtitle: config summary (raw data, no i18n).
    let subtitle = node_subtitle(&node);
    // Live probe badge: last published value (pnex-display source
    // only), cleared on engine stop / save / deploy by the parent.
    // Debug nodes too: their last message, visible in every mode.
    let display_badge = match &node.kind {
        pnex_core::FlowNodeKind::Display { .. }
        | pnex_core::FlowNodeKind::Debug { .. }
        | pnex_core::FlowNodeKind::CameraSource { .. }
        | pnex_core::FlowNodeKind::ControlSource { .. }
        | pnex_core::FlowNodeKind::VisionDetect { .. }
        | pnex_core::FlowNodeKind::VisionCaption { .. }
        | pnex_core::FlowNodeKind::MediaFuse { .. }
        | pnex_core::FlowNodeKind::LlmText { .. }
        | pnex_core::FlowNodeKind::PageWrite { .. }
        | pnex_core::FlowNodeKind::PagePdf { .. }
        | pnex_core::FlowNodeKind::TextDecide { .. }
        // Rejected messages surface here (O66, O69).
        | pnex_core::FlowNodeKind::Calc { .. }
        | pnex_core::FlowNodeKind::DeviceWrite { .. } => {
            cx.display_values.read().get(&node.id).cloned()
        }
        _ => None,
    };
    // Status badges (D103) carry their text/detail/colour in `status`.
    let display_badge = display_badge.map(|mut b| {
        if let Some(st) = &b.status {
            b.label = debug::status_label(st);
            b.pretty = Some(debug::status_pretty(st));
        }
        b
    });
    let (badge_fill, badge_stroke, badge_text) =
        match display_badge.as_ref().and_then(|b| b.status.as_ref()) {
            Some(st) => match st.level {
                pnex_core::vision::NodeStatusLevel::Ok => (
                    "var(--color-emerald-50, #ecfdf5)",
                    "var(--color-emerald-500, #10b981)",
                    "var(--color-emerald-700, #047857)",
                ),
                pnex_core::vision::NodeStatusLevel::Warn => (
                    "var(--color-amber-50, #fffbeb)",
                    "var(--color-amber-500, #f59e0b)",
                    "var(--color-amber-700, #b45309)",
                ),
                pnex_core::vision::NodeStatusLevel::Error => (
                    "var(--color-red-50, #fef2f2)",
                    "var(--color-red-500, #ef4444)",
                    "var(--color-red-700, #b91c1c)",
                ),
            },
            None => (
                "var(--color-cyan-50, #ecfeff)",
                "var(--color-cyan-500, #06b6d4)",
                "var(--color-cyan-700, #0e7490)",
            ),
        };
    // Precomputed output ports (no `let` in rsx): one per pin +
    // "all" for device-read, a single one for every other kind. Labels
    // shown to the right of the anchors ("all" port included). Dynamic
    // height: the node grows with the number of ports (not PORT_PITCH).
    let out_count = state::output_count_of(&node);
    let accepts_input = geometry::accepts_input(&node);
    let node_h = geometry::node_height_for(&node);
    // Port labels shown as soon as there are several ports, and always
    // for a function (a single named output must show its name;
    // a function without declared output keeps its single unlabelled port).
    let show_port_labels = out_count > 1
        || matches!(&node.kind, pnex_core::FlowNodeKind::PnexFunction { .. })
        || matches!(&node.kind, pnex_core::FlowNodeKind::JsonSplit { config } if !config.keys.is_empty());
    let port_rows: Vec<(usize, f64, String, String)> = match &node.kind {
        pnex_core::FlowNodeKind::DeviceRead { config } => {
            // y RELATIVE to the node: circles are rendered inside the translated <g>
            // (port_out_at gives the absolute — for the wires layer only).
            let rel_y = |port: usize| node_h * (port + 1) as f64 / (out_count + 1) as f64;
            let mut rows: Vec<(usize, f64, String, String)> = config
                .pins
                .iter()
                .enumerate()
                .map(|(i, pin)| (i, rel_y(i), pin.clone(), node.id.clone()))
                .collect();
            rows.push((
                config.pins.len(),
                rel_y(config.pins.len()),
                t!("flow-port-device-name").to_string(),
                node.id.clone(),
            ));
            rows
        }
        pnex_core::FlowNodeKind::DeviceWrite { .. } => {
            let rel_y = |port: usize| node_h * (port + 1) as f64 / (out_count + 1) as f64;
            vec![
                (0, rel_y(0), String::new(), node.id.clone()),
                (
                    1,
                    rel_y(1),
                    t!("flow-port-device-name").to_string(),
                    node.id.clone(),
                ),
            ]
        }
        pnex_core::FlowNodeKind::PnexFunction { config } => {
            let rel_y = |port: usize| node_h * (port + 1) as f64 / (out_count + 1) as f64;
            geometry::function_output_labels(&config.outputs)
                .into_iter()
                .enumerate()
                .map(|(i, label)| (i, rel_y(i), label, node.id.clone()))
                .collect()
        }
        pnex_core::FlowNodeKind::JsonSplit { config } => {
            let rel_y = |port: usize| node_h * (port + 1) as f64 / (out_count + 1) as f64;
            geometry::split_output_labels(&config.keys)
                .into_iter()
                .enumerate()
                .map(|(i, label)| (i, rel_y(i), label, node.id.clone()))
                .collect()
        }
        pnex_core::FlowNodeKind::ControlSource { config } => {
            // One port per listened control, labelled by its key; a node
            // with no control yet still shows its (unlabelled) output.
            let rel_y = |port: usize| node_h * (port + 1) as f64 / (out_count + 1) as f64;
            if config.controls.is_empty() {
                vec![(0, rel_y(0), String::new(), node.id.clone())]
            } else {
                config
                    .controls
                    .iter()
                    .map(|id| {
                        let key = crate::api::controls::key_of(id);
                        crate::api::controls::short_key(&key).to_string()
                    })
                    .enumerate()
                    .map(|(i, label)| (i, rel_y(i), label, node.id.clone()))
                    .collect()
            }
        }
        pnex_core::FlowNodeKind::MemoryRead { config } => {
            // Port 0 = every key as one object, then one port per key.
            let rel_y = |port: usize| node_h * (port + 1) as f64 / (out_count + 1) as f64;
            std::iter::once(t!("flows-memory-port-all").to_string())
                .chain(config.keys.iter().cloned())
                .enumerate()
                .map(|(i, label)| (i, rel_y(i), label, node.id.clone()))
                .collect()
        }
        pnex_core::FlowNodeKind::CoolProp { config } => {
            // Port 0 = all outputs as one object, then one port per output,
            // then the phase port.
            let rel_y = |port: usize| node_h * (port + 1) as f64 / (out_count + 1) as f64;
            let mut labels = vec![t!("flows-coolprop-port-all").to_string()];
            labels.extend(
                config
                    .outputs
                    .iter()
                    .map(|o| geometry::coolprop_quantity_label(o, config.output_unit(o))),
            );
            if config.include_phase {
                labels.push(t!("flows-coolprop-port-phase").to_string());
            }
            labels
                .into_iter()
                .enumerate()
                .map(|(i, label)| (i, rel_y(i), label, node.id.clone()))
                .collect()
        }
        pnex_core::FlowNodeKind::PagePdf { .. } => {
            // Port 0 = PDF ready, port 1 = AI version awaiting approval.
            let rel_y = |port: usize| node_h * (port + 1) as f64 / (out_count + 1) as f64;
            [t!("flow-port-pdf-ready"), t!("flow-port-pdf-approval")]
                .into_iter()
                .enumerate()
                .map(|(i, label)| (i, rel_y(i), label.to_string(), node.id.clone()))
                .collect()
        }
        pnex_core::FlowNodeKind::VisionTrack { .. } => {
            // Port 0 = current tracks (→ zones), port 1 = appear/disappear.
            let rel_y = |port: usize| node_h * (port + 1) as f64 / (out_count + 1) as f64;
            [t!("flow-port-tracks"), t!("flow-port-track-events")]
                .into_iter()
                .enumerate()
                .map(|(i, label)| (i, rel_y(i), label.to_string(), node.id.clone()))
                .collect()
        }
        pnex_core::FlowNodeKind::Anomaly { .. }
        | pnex_core::FlowNodeKind::Forecast { .. }
        | pnex_core::FlowNodeKind::Weather { .. }
        | pnex_core::FlowNodeKind::WebSearch { .. }
        | pnex_core::FlowNodeKind::AgentRun { .. }
        | pnex_core::FlowNodeKind::PipelineAsk { .. }
        | pnex_core::FlowNodeKind::MailSend { .. }
        | pnex_core::FlowNodeKind::OrgResolve { .. }
        | pnex_core::FlowNodeKind::WebVisit { .. }
        | pnex_core::FlowNodeKind::SiteCrawl { .. } => {
            let rel_y = |port: usize| node_h * (port + 1) as f64 / (out_count + 1) as f64;
            geometry::predict_output_labels(&node.kind)
                .into_iter()
                .enumerate()
                .map(|(i, label)| (i, rel_y(i), label, node.id.clone()))
                .collect()
        }
        _ => vec![(0usize, node_h / 2.0, String::new(), node.id.clone())],
    };
    // Labeled input anchors (one per row — device-write output pins, function
    // declared inputs). The engine has a single input: the wire lands on the
    // row closest to the source (`port_in_near`); real routing stays payload
    // driven. Anchors are grabbable: a drag started on one wires in
    // **reverse** (Node-RED school — the hovered node becomes the source).
    let in_anchor_rows: Vec<(f64, String, String, String)> = match &node.kind {
        pnex_core::FlowNodeKind::DeviceWrite { config } => {
            let rows = geometry::input_anchor_rows(&node, node_h);
            let pins = geometry::write_anchor_labels(config);
            rows.into_iter()
                .zip(pins)
                .map(|(y, pin)| (y, pin.clone(), pin, node.id.clone()))
                .collect()
        }
        pnex_core::FlowNodeKind::PnexFunction { config } => {
            let rows = geometry::input_anchor_rows(&node, node_h);
            let names: Vec<String> = config.inputs.iter().map(|i| i.name.clone()).collect();
            rows.into_iter()
                .zip(names)
                .map(|(y, name)| (y, name.clone(), name, node.id.clone()))
                .collect()
        }
        pnex_core::FlowNodeKind::JsonMerge { config } => {
            let rows = geometry::input_anchor_rows(&node, node_h);
            rows.into_iter()
                .zip(config.inputs.iter().cloned())
                .map(|(y, name)| (y, name.clone(), name, node.id.clone()))
                .collect()
        }
        pnex_core::FlowNodeKind::PnexNotify { config } => {
            let rows = geometry::input_anchor_rows(&node, node_h);
            rows.into_iter()
                .zip(geometry::notify_input_labels(config))
                .map(|(y, name)| (y, name.clone(), name, node.id.clone()))
                .collect()
        }
        pnex_core::FlowNodeKind::CoolProp { config } => {
            // Pin = input key (routing), label = quantity + unit.
            let rows = geometry::input_anchor_rows(&node, node_h);
            let inputs = [
                (
                    config.v1_key.clone(),
                    geometry::coolprop_quantity_label(&config.input1, &config.unit1),
                ),
                (
                    config.v2_key.clone(),
                    geometry::coolprop_quantity_label(&config.input2, &config.unit2),
                ),
            ];
            rows.into_iter()
                .zip(inputs)
                .map(|(y, (pin, label))| (y, pin, label, node.id.clone()))
                .collect()
        }
        _ => vec![],
    };
    // Text zone of the node (title + subtitle): when port labels are shown,
    // the right edge holds the output label column and the left edge the
    // input anchor labels — reserve both (~5 px/char at font 9, plus pad
    // and a breathing gap) and center the text in what remains. Clamped so
    // long labels can't collapse the zone.
    let right_reserve = match port_rows.iter().map(|r| r.2.chars().count()).max() {
        Some(n) if show_port_labels && n > 0 => (n as f64 * 5.0 + 18.0).clamp(36.0, 92.0),
        _ => 0.0,
    };
    // Declared value of each pin row (O70): a pill right of its label.
    let pills: Vec<Option<String>> = in_anchor_rows
        .iter()
        .map(|r| match &node.kind {
            pnex_core::FlowNodeKind::DeviceWrite { config } => config
                .values
                .get(&r.1)
                .and_then(geometry::declared_pill)
                .map(|p| match p {
                    geometry::DeclaredPill::On => t!("flows-declared-on"),
                    geometry::DeclaredPill::Off => t!("flows-declared-off"),
                    geometry::DeclaredPill::Duty(d) => t!("flows-declared-duty", duty: d),
                }),
            _ => None,
        })
        .collect();
    let pill_w = |text: &str| text.chars().count() as f64 * 5.5 + 8.0;
    let left_reserve = match in_anchor_rows
        .iter()
        .zip(&pills)
        .map(|(r, p)| {
            r.2.chars().count() as f64 * 5.0 + p.as_deref().map_or(0.0, |t| pill_w(t) + 4.0)
        })
        .fold(0.0, f64::max)
    {
        w if w > 0.0 => (w + 14.0).clamp(0.0, 84.0),
        _ => 0.0,
    };
    let pill_rows: Vec<(f64, f64, f64, String)> = in_anchor_rows
        .iter()
        .zip(&pills)
        .filter_map(|(r, p)| {
            let text = p.clone()?;
            Some((
                r.0,
                8.0 + r.2.chars().count() as f64 * 5.0 + 4.0,
                pill_w(&text),
                text,
            ))
        })
        .collect();
    // Icon tile at the left of the text zone, the text left-aligned after it.
    let tile_x = left_reserve + 8.0;
    let tile_y = (node_h - geometry::TILE).max(0.0) / 2.0;
    let text_x = tile_x + geometry::TILE + 8.0;
    // Title and subtitle cut to the zone (~6.6 px/char at font 12 semibold,
    // ~5.6 at font 10) so they never run under the port labels.
    let room = (geometry::NODE_W - text_x - right_reserve - 6.0).max(24.0);
    let fit = |text: String, px: f64| {
        let max = (room / px).max(4.0) as usize;
        if text.chars().count() > max {
            format!("{}…", text.chars().take(max - 1).collect::<String>())
        } else {
            text
        }
    };
    let title_full = title.clone();
    let title = fit(title, 6.6);
    let subtitle = fit(subtitle, 5.6);
    // Captured by every closure (the component captures `node` only once).
    let node_id = node.id.clone();
    // One clone per closure that takes it (E0382 — no Copy on String).
    let node_id_in_anchor = node_id.clone();
    // Live badge: precomputations for the rsx closures (no `let` in rsx,
    // and only one closure can take ownership of the pretty view).
    // The frame wraps the text (monospace 9 ≈ 5.4 px/char), centred under the
    // node; past two node widths the text is cut, the full one in a tooltip.
    let badge_full = display_badge.as_ref().map(|b| b.label.clone());
    let badge_label = badge_full.clone().map(|l| {
        let max = ((2.0 * geometry::NODE_W - 10.0) / 5.4) as usize;
        if l.chars().count() > max {
            format!("{}…", l.chars().take(max - 1).collect::<String>())
        } else {
            l
        }
    });
    let badge_w = badge_label.as_ref().map_or(0.0, |l| {
        (l.chars().count() as f64 * 5.4 + 10.0).max(geometry::NODE_W - 8.0)
    });
    let badge_x = (geometry::NODE_W - badge_w) / 2.0;
    let badge_title = badge_full.unwrap_or_default();
    let badge_clickable = display_badge
        .as_ref()
        .map(|b| b.pretty.is_some())
        .unwrap_or(false);
    let badge_pretty_click = display_badge.as_ref().and_then(|b| b.pretty.clone());
    let node_id_badge = node_id.clone();

    rsx! {
        g {
            transform: "translate({pos.x} {pos.y})",
            onpointerdown: move |event| {
                event.stop_propagation();
                let Some(rect) = geometry::canvas_rect() else {
                    return;
                };
                let client = client_of(&event);
                let point = geometry::to_graph(client, rect, cx.pan.cloned(), cx.zoom.cloned());
                let grab = (point.0 - pos.x, point.1 - pos.y);
                cx.selected_node.set(Some(node_id.clone()));
                cx.selected_group.set(None);
                let frame = {
                    let graph = cx.graph.peek();
                    groups::group_of(&graph, &node_id)
                        .and_then(|g| groups::frame(&graph, g))
                };
                cx.interaction
                    .set(Interaction::Dragging {
                        id: node_id.clone(),
                        grab,
                        rect,
                        frame,
                    });
            },
            title { "{title_full}" }
            rect {
                width: "{geometry::NODE_W}",
                height: "{node_h}",
                rx: "{graph_style::NODE_RADIUS}",
                fill: graph_style::NODE_FILL,
                stroke,
                "stroke-width": stroke_w,
                style: "cursor: grab",
            }
            g {
                transform: "translate({tile_x} {tile_y})",
                "pointer-events": "none",
                rect {
                    width: "{geometry::TILE}",
                    height: "{geometry::TILE}",
                    rx: "5",
                    fill: family.soft(),
                }
                // Chrome ignores CSS width/height on a nested <svg>: the
                // 16 px viewport has to come from SVG attributes.
                svg {
                    x: "6",
                    y: "6",
                    width: "16",
                    height: "16",
                    style: "color: {family.color()}",
                    IconView { icon: kind_glyph, class: "h-4 w-4".to_string() }
                }
            }
            // Title + subtitle vertically centred.
            text {
                x: "{text_x}",
                y: "{node_h / 2.0 - 3.0}",
                "font-size": "12",
                "font-weight": "600",
                fill: "var(--color-gray-800)",
                "pointer-events": "none",
                {title}
            }
            text {
                x: "{text_x}",
                y: "{node_h / 2.0 + 11.0}",
                "font-size": "10",
                "font-family": "var(--font-mono)",
                fill: "var(--color-gray-500)",
                "pointer-events": "none",
                {subtitle}
            }
            // Input port of plain single-input nodes (device-write omits it
            // — its pin rows carry the visual; event sources have none).
            // Grabbable like the pin rows: drag from the anchor wires in
            // reverse.
            if in_anchor_rows.is_empty() && accepts_input {
                circle {
                    cx: "0",
                    cy: "{node_h / 2.0}",
                    r: "10",
                    fill: "transparent",
                    onpointerdown: move |event| {
                        event.stop_propagation();
                        start_reverse_wiring(cx, node_id_in_anchor.clone(), None, event);
                    },
                }
                circle {
                    cx: "0",
                    cy: "{node_h / 2.0}",
                    r: "{geometry::PORT_R}",
                    fill: graph_style::NODE_FILL,
                    stroke: graph_style::LINK_STROKE,
                    "stroke-width": "1.5",
                    "pointer-events": "none",
                }
            }
            for (anchor_y, pin_for_closure, pin_label, row_node_id) in in_anchor_rows.clone() {
                g {
                    // Invisible halo: grab target ≥ 20 graph px (the visible
                    // dot is 8 px — too thin for a finger as for a mouse).
                    circle {
                        cx: "0",
                        cy: "{anchor_y}",
                        r: "10",
                        fill: "transparent",
                        onpointerdown: move |event| {
                            event.stop_propagation();
                            start_reverse_wiring(
                                cx,
                                row_node_id.clone(),
                                Some(pin_for_closure.clone()),
                                event,
                            );
                        },
                    }
                    circle {
                        cx: "0",
                        cy: "{anchor_y}",
                        r: "{geometry::PORT_R}",
                        fill: graph_style::NODE_FILL,
                        stroke: graph_style::LINK_STROKE,
                        "stroke-width": "1.5",
                        "pointer-events": "none",
                    }
                    text {
                        x: "8",
                        y: "{anchor_y + 3.0}",
                        "font-size": "9",
                        fill: "var(--color-gray-500, #6b7280)",
                        "pointer-events": "none",
                        {pin_label}
                    }
                }
            }
            for (pill_y, pill_x, pill_width, pill_text) in pill_rows.clone() {
                g { "pointer-events": "none",
                    rect {
                        x: "{pill_x}",
                        y: "{pill_y - 6.0}",
                        width: "{pill_width}",
                        height: "12",
                        rx: "6",
                        fill: Family::Action.soft(),
                    }
                    text {
                        x: "{pill_x + pill_width / 2.0}",
                        y: "{pill_y + 3.0}",
                        "text-anchor": "middle",
                        "font-size": "9",
                        "font-weight": "600",
                        fill: Family::Action.color(),
                        {pill_text}
                    }
                }
            }
            // Output ports (start wiring with their index).
            for (port_index, port_y, port_label, port_node_id) in port_rows.clone() {
                g {
                    // The data type of the port, on hover (D1111).
                    title {
                        {
                            super::wire_types::output_type(&cx.graph.read(), &port_node_id, port_index)
                                .label()
                        }
                    }
                    circle {
                        cx: "{geometry::NODE_W}",
                        cy: "{port_y}",
                        r: "{geometry::PORT_R}",
                        fill: graph_style::NODE_FILL,
                        stroke: graph_style::LINK_STROKE,
                        "stroke-width": "1.5",
                        "pointer-events": "none",
                    }
                    // Grab halo (≥ 20 graph px, like the input anchors).
                    circle {
                        cx: "{geometry::NODE_W}",
                        cy: "{port_y}",
                        r: "10",
                        fill: "transparent",
                        style: "cursor: crosshair",
                        onpointerdown: move |event| {
                            event.stop_propagation();
                            let Some(rect) = geometry::canvas_rect() else {
                                return;
                            };
                            let client = client_of(&event);
                            let cursor = geometry::to_graph(client, rect, cx.pan.cloned(), cx.zoom.cloned());
                            cx.selected_node.set(Some(port_node_id.clone()));
                            cx.interaction
                                .set(Interaction::Wiring {
                                    from_id: port_node_id.clone(),
                                    port: port_index,
                                    cursor,
                                    hover_target: None,
                                    reverse: false,
                                    pin: None,
                                });
                        },
                    }
                    if !port_label.is_empty() && show_port_labels {
                        text {
                            x: "{geometry::NODE_W - 12.0}",
                            y: "{port_y + 3.0}",
                            "text-anchor": "end",
                            "font-size": "9",
                            fill: "var(--color-gray-500, #6b7280)",
                            "pointer-events": "none",
                            {port_label}
                        }
                    }
                }
            }
            // Live probe badge (pill under the node): truncated
            // shorthand; JSON object/array → clickable pill, the pretty
            // view opens in a modal (SVG text does not wrap to
            // multi-line).
            if let Some(label) = badge_label {
                g {
                    onpointerdown: move |event| {
                        // The opening click must not start a pan/drag
                        // of the background (scalar badge: nothing to open, transparent
                        // to gestures as before).
                        if badge_clickable {
                            event.stop_propagation();
                        }
                    },
                    // `pointerup`, not `click`: touches on the canvas get no
                    // click (see `pinch.rs`, ghost click suppression).
                    onpointerup: move |event| {
                        if let Some(pretty) = badge_pretty_click.clone() {
                            event.stop_propagation();
                            cx.expanded_display.set(Some((node_id_badge.clone(), pretty)));
                        }
                    },
                    title { "{badge_title}" }
                    rect {
                        x: "{badge_x}",
                        y: "{node_h + 4.0}",
                        width: "{badge_w}",
                        height: "16",
                        rx: "4",
                        fill: badge_fill,
                        stroke: badge_stroke,
                        "stroke-width": "1",
                        style:
                        if badge_clickable {
                            "cursor: pointer"
                        } else {
                            "pointer-events: none"
                        },
                    }
                    text {
                        x: "{geometry::NODE_W / 2.0}",
                        y: "{node_h + 15.0}",
                        "text-anchor": "middle",
                        "font-size": "9",
                        "font-family": "monospace",
                        fill: badge_text,
                        "pointer-events": "none",
                        {label}
                    }
                }
            }
        }
    }
}

/// Anomaly / forecast subtitle: method or model wire name · input key
/// (raw config data, not localized — same school as the other subtitles).
fn predict_subtitle(method: &str, key: &str) -> String {
    if key.is_empty() {
        method.to_string()
    } else {
        format!("{method} · {key}")
    }
}

/// Vision-detect subtitle: model name (resolved by the inspector cache,
/// else a short id) · picked labels (`all` when unfiltered).
fn vision_subtitle(config: &pnex_core::vision::VisionDetectConfig) -> String {
    if config.model_id.is_empty() {
        return "—".into();
    }
    let model = crate::state::vision::model_name(&config.model_id)
        .unwrap_or_else(|| config.model_id.chars().take(8).collect());
    let labels = if config.labels.is_empty() {
        "all".to_string()
    } else {
        config.labels.join(", ")
    };
    let text = format!("{model} · {labels}");
    let short: String = text.chars().take(30).collect();
    if text.chars().count() > 30 {
        format!("{short}…")
    } else {
        short
    }
}

/// Config summary shown under the label (data, no i18n).
fn node_subtitle(node: &FlowNode) -> String {
    match &node.kind {
        pnex_core::FlowNodeKind::Inject { config } => {
            if let Some(repeat) = config.repeat_secs {
                format!("{repeat} s")
            } else if !config.cron.is_empty() {
                config.cron.clone()
            } else if let Some(delay) = config.once_delay_secs {
                format!("+{delay} s")
            } else {
                "—".into()
            }
        }
        pnex_core::FlowNodeKind::Value { config } => {
            // Truncation safe (chars, not bytes — accented values).
            let short: String = config.value.to_string().chars().take(22).collect();
            if config.value.to_string().chars().count() > 22 {
                format!("{short}…")
            } else {
                short
            }
        }
        pnex_core::FlowNodeKind::DeviceRead { config } => {
            let n = config.pins.len();
            if config.device_id.is_empty() {
                "—".into()
            } else {
                // Compact on purpose: the canvas subtitle shares the node
                // width with the right-hand port-label column.
                let plural = if n == 1 { "" } else { "s" };
                format!(
                    "{} · {n} pin{plural} · {}s",
                    config.device_id, config.window_secs
                )
            }
        }
        pnex_core::FlowNodeKind::DeviceWrite { config } => {
            if config.device_id.is_empty() {
                "—".into()
            } else {
                let n = config.anchors().count();
                let plural = if n == 1 { "" } else { "s" };
                format!("{} · {n} output{plural}", config.device_id)
            }
        }
        pnex_core::FlowNodeKind::Calc { config } => {
            let short: String = config.expression.chars().take(22).collect();
            if config.expression.chars().count() > 22 {
                format!("{short}…")
            } else if short.is_empty() {
                "—".into()
            } else {
                short
            }
        }
        pnex_core::FlowNodeKind::Metric { config } => {
            if config.metric_name.is_empty() {
                "—".into()
            } else {
                pnex_core::etl_metric_name(&config.metric_name)
            }
        }
        pnex_core::FlowNodeKind::CoolProp { config } => {
            let name = if config.fluid_label.is_empty() {
                &config.fluid_spec
            } else {
                &config.fluid_label
            };
            let spec: String = name.chars().take(24).collect();
            if name.chars().count() > 24 {
                format!("{spec}…")
            } else {
                spec
            }
        }
        pnex_core::FlowNodeKind::Display { .. } => "display".into(),
        pnex_core::FlowNodeKind::RegTtHeat { config }
        | pnex_core::FlowNodeKind::RegTtCool { config } => {
            if config.actuator_pin.is_empty() {
                "—".into()
            } else {
                format!("{} → {}", config.setpoint, config.actuator_pin)
            }
        }
        pnex_core::FlowNodeKind::RegPid { config } => {
            if config.actuator_pin.is_empty() {
                "—".into()
            } else {
                format!(
                    "{} → {} · Kp{} · {} s",
                    config.setpoint, config.actuator_pin, config.kp, config.cycle_time_secs
                )
            }
        }
        pnex_core::FlowNodeKind::PnexNotify { config } => {
            let n = config.channel_ids.len();
            let vars = config.template_vars.len();
            if config.template_id.is_nil() {
                "template ?".into()
            } else if n == 0 {
                "channel ?".into()
            } else {
                // Compact English, like the device-read subtitle.
                let plural = if n == 1 { "" } else { "s" };
                if vars > 0 {
                    format!("{n} channel{plural}, {vars} var")
                } else {
                    format!("{n} channel{plural}")
                }
            }
        }
        pnex_core::FlowNodeKind::ApiIn { config } if config.route.is_empty() => "—".into(),
        pnex_core::FlowNodeKind::ApiIn { config } => {
            format!("{} /{}", config.method.as_str(), config.route)
        }
        pnex_core::FlowNodeKind::ApiOut { config } if config.body.is_empty() => "payload".into(),
        pnex_core::FlowNodeKind::ApiOut { config } => format!("{{ {} }}", config.body.len()),
        pnex_core::FlowNodeKind::OutpostRead { config } if config.read.is_empty() => "—".into(),
        pnex_core::FlowNodeKind::OutpostRead { config } => {
            format!("{} · {}", config.read, config.outpost)
        }
        pnex_core::FlowNodeKind::NamedRequest { config } => match &config.inline {
            Some(i) => {
                let host = i
                    .target
                    .as_ref()
                    .map_or(i.definition.connector.as_str(), |t| {
                        t.url
                            .split_once("://")
                            .map_or("", |(_, r)| r.split('/').next().unwrap_or(r))
                    });
                let verb = crate::components::named_request::verb(&i.definition);
                match host {
                    "" if i.target.is_none() => t!("nr-tables").to_string(),
                    "" => "—".into(),
                    host => format!("{verb} {}", host.chars().take(24).collect::<String>()),
                }
            }
            None if config.saved.is_none() => "—".into(),
            None => t!("nr-node-saved-short").to_string(),
        },
        pnex_core::FlowNodeKind::PnexFunction { config } => {
            if config.function_id == 0 {
                "—".into()
            } else {
                format!("{} v{}", config.function_name, config.version_number)
            }
        }
        pnex_core::FlowNodeKind::JsonSplit { .. } => "split".into(),
        pnex_core::FlowNodeKind::JsonMerge { config } => {
            format!("key \"{}\"", config.default_key)
        }
        pnex_core::FlowNodeKind::CameraSource { config } => {
            let slug = if config.source.is_device() {
                &config.device_id
            } else {
                &config.stream
            };
            if slug.is_empty() {
                "—".into()
            } else if config.max_fps > 0.0 {
                format!("{slug} · ≤{} fps", config.max_fps)
            } else {
                slug.clone()
            }
        }
        pnex_core::FlowNodeKind::VideoRecord { config } => {
            // Compact data summary: segment length · retention (∞ = forever).
            if config.retention_days == 0 {
                format!("{} s · ∞", config.segment_secs)
            } else {
                format!("{} s · {} d", config.segment_secs, config.retention_days)
            }
        }
        pnex_core::FlowNodeKind::VisionDetect { config } => vision_subtitle(config),
        // Interval · crop · org prompt.
        pnex_core::FlowNodeKind::VisionCaption { config } => {
            let crop = if config.crop_best { " · crop" } else { "" };
            let ask = match config.prompt_ref.as_str() {
                "" => String::new(),
                name => format!(" · {name}"),
            };
            format!("1 / {} s{crop}{ask}", config.min_interval_secs)
        }
        // Question ids, or a dash until one is written.
        pnex_core::FlowNodeKind::TextDecide { config } => {
            let ids: Vec<&str> = config.questions.iter().map(|q| q.id.as_str()).collect();
            let text = if ids.is_empty() {
                "—".to_string()
            } else {
                ids.join(", ")
            };
            let short: String = text.chars().take(30).collect();
            if text.chars().count() > 30 {
                format!("{short}…")
            } else {
                text
            }
        }
        // Source · approval.
        pnex_core::FlowNodeKind::PagePdf { config } => {
            let src = match config.source {
                pnex_core::pages::PagePdfSource::Message => "msg",
                pnex_core::pages::PagePdfSource::LatestSendable => "latest",
            };
            if config.require_approval {
                format!("{src} · ✓")
            } else {
                src.to_string()
            }
        }
        // New page title template, or "+ page" in append mode.
        pnex_core::FlowNodeKind::PageWrite { config } => match config.mode {
            pnex_core::pages::PageWriteMode::NewPage => config.title.clone(),
            pnex_core::pages::PageWriteMode::Append => "+ …".to_string(),
        },
        // Start of the instruction.
        pnex_core::FlowNodeKind::LlmText { config } => {
            // The org prompt gives the task in place of the text of the node (D1174).
            let task = if config.prompt_ref.is_empty() {
                &config.prompt
            } else {
                &config.prompt_ref
            };
            let text: String = task.chars().take(28).collect();
            if task.chars().count() > 28 {
                format!("{text}…")
            } else {
                text
            }
        }
        // Window · language.
        pnex_core::FlowNodeKind::MediaFuse { config } => {
            let lang = if config.language.is_empty() {
                "auto"
            } else {
                config.language.as_str()
            };
            format!("{} s · {lang}", config.window_secs)
        }
        // High score · lost delay.
        pnex_core::FlowNodeKind::VisionTrack { config } => {
            format!("≥ {} · {} s", config.high_score, config.lost_after_secs)
        }
        // Zone names, or a dash until one is drawn.
        pnex_core::FlowNodeKind::VisionZone { config } => {
            let names: Vec<&str> = config.zones.iter().map(|z| z.name.as_str()).collect();
            let text = if names.is_empty() {
                "—".to_string()
            } else {
                names.join(", ")
            };
            let short: String = text.chars().take(30).collect();
            if text.chars().count() > 30 {
                format!("{short}…")
            } else {
                text
            }
        }
        pnex_core::FlowNodeKind::EventLog { config } => {
            // Normalized stream name (what the events page lists) · level.
            let stream =
                pnex_core::events::event_stream_name(&config.stream).unwrap_or_else(|| "—".into());
            format!("{stream} · {}", config.level.wire())
        }
        pnex_core::FlowNodeKind::MemoryWrite { config } => {
            // key · lifetime
            let key = if config.key.is_empty() {
                "—"
            } else {
                config.key.as_str()
            };
            format!(
                "{key} · {}",
                pnex_core::memory::format_duration_secs(config.ttl_secs)
            )
        }
        pnex_core::FlowNodeKind::ControlSource { config } => match config.controls.as_slice() {
            [] => "—".into(),
            [one] => crate::api::controls::key_of(one),
            [first, rest @ ..] => {
                format!("{} +{}", crate::api::controls::key_of(first), rest.len())
            }
        },
        pnex_core::FlowNodeKind::MailReceived { config } => match config.mailboxes.len() {
            0 => "—".into(),
            n => format!("✉ {n}"),
        },
        pnex_core::FlowNodeKind::ActionTrigger { config } => {
            if config.action.is_empty() {
                "—".into()
            } else {
                format!("{} · {}", config.object_type, config.action)
            }
        }
        pnex_core::FlowNodeKind::DatasetTrigger { config } => match config.dataset.as_str() {
            "" => "—".into(),
            d => d.to_string(),
        },
        pnex_core::FlowNodeKind::TableConsumer { config } => match config.dataset.as_str() {
            "" => "—".into(),
            d => d.to_string(),
        },
        // An org pipeline's id says nothing: its pack ref, or the event.
        pnex_core::FlowNodeKind::PipelineTrigger { config } => match config.pack_key() {
            Some(_) => config.pipeline.clone(),
            None if config.pipeline.is_empty() => "—".into(),
            None => match config.on.as_str() {
                "run_finished" => t!("flows-pipeline-trigger-run-finished"),
                "partition_completed" => t!("flows-pipeline-trigger-partition-completed"),
                "caught_up" => t!("flows-pipeline-trigger-caught-up"),
                _ => t!("flows-pipeline-trigger-all"),
            }
            .to_string(),
        },
        pnex_core::FlowNodeKind::OntologyTrigger { config } => match config.object_type.as_str() {
            "" => "—".into(),
            t => t.to_string(),
        },
        // The agent's name lives in the org: the subtitle shows the mapped inputs.
        pnex_core::FlowNodeKind::PipelineAsk { config } => match config.pipeline.as_str() {
            "" => "—".into(),
            // The id of one of the org says nothing.
            p if !p.contains('/') => t!("flows-pipeline-ask-own").to_string(),
            p => p.to_string(),
        },
        // A rule's name lives in the org: the subtitle shows its parameters.
        pnex_core::FlowNodeKind::AgentRun { config } if !config.recipe_id.is_empty() => {
            let values: Vec<_> = config.params.values().cloned().collect();
            format!("⌘ {}", values.join(", "))
        }
        pnex_core::FlowNodeKind::AgentRun { config } if config.agent_id.is_empty() => "—".into(),
        pnex_core::FlowNodeKind::AgentRun { config } => format!("⇢ {}", config.inputs.len()),
        pnex_core::FlowNodeKind::AgentRunFinished { config } if config.agent_id.is_empty() => {
            "*".into()
        }
        pnex_core::FlowNodeKind::AgentRunFinished { .. } => "1".into(),
        pnex_core::FlowNodeKind::OntologyQuery { config } => match config.object_type.as_str() {
            "" => "—".into(),
            t => format!("{t} · {}", config.filters.len()),
        },
        pnex_core::FlowNodeKind::OntologyAggregate { config } => {
            match config.object_type.as_str() {
                "" => "—".into(),
                t => format!("{t} · {}", config.metrics.len()),
            }
        }
        pnex_core::FlowNodeKind::OntologyOutboxRead { config }
        | pnex_core::FlowNodeKind::OntologyOutboxAck { config } => match config.consumer.as_str() {
            "" => "—".into(),
            c => c.into(),
        },
        pnex_core::FlowNodeKind::ObjectUpsert { config } => match config.object_type.as_str() {
            "" => "—".into(),
            t => format!("{t} · {}", config.key),
        },
        pnex_core::FlowNodeKind::CaseDetection { config } => match config.object_type.as_str() {
            "" => "—".into(),
            t => t.to_string(),
        },
        pnex_core::FlowNodeKind::IdentityMatch { config } => match config.object_type.as_str() {
            "" => "—".into(),
            t => t.to_string(),
        },
        pnex_core::FlowNodeKind::LinkUpsert { config } => match config.link_type.as_str() {
            "" => "—".into(),
            l if config.close => format!("✕ {l}"),
            l => l.to_string(),
        },
        pnex_core::FlowNodeKind::MediaSource { config } => match config.streams.as_slice() {
            [] => "—".into(),
            [one] => one.clone(),
            [first, rest @ ..] => format!("{first} +{}", rest.len()),
        },
        pnex_core::FlowNodeKind::TopicClassify { config } => format!("v{}", config.version),
        pnex_core::FlowNodeKind::RangeUpsert { config } => {
            format!("{} · {}", config.scope_kind, config.origin)
        }
        // The rule's name lives in the org: the subtitle shows its parameters.
        pnex_core::FlowNodeKind::WebSearch { config } if config.provider.is_empty() => {
            format!("{} max", config.limit)
        }
        pnex_core::FlowNodeKind::WebSearch { config } => {
            format!("{} · {} max", config.provider, config.limit)
        }
        pnex_core::FlowNodeKind::OrgResolve { config } => {
            format!("≥ {} · +{}", config.threshold, config.gap)
        }
        pnex_core::FlowNodeKind::MailSend { config } if config.mailbox.is_empty() => "—".into(),
        pnex_core::FlowNodeKind::MailSend { .. } => "✉ 1".into(),
        pnex_core::FlowNodeKind::WebVisit { config } if config.legal_page => "+ legal".into(),
        pnex_core::FlowNodeKind::WebVisit { .. } => String::new(),
        pnex_core::FlowNodeKind::CheckRecord { .. }
        | pnex_core::FlowNodeKind::DocumentText { .. }
        | pnex_core::FlowNodeKind::GeoGeocode { .. }
        | pnex_core::FlowNodeKind::SheetWrite { .. } => String::new(),
        pnex_core::FlowNodeKind::SiteCrawl { config } => format!("{} max", config.max_pages),
        pnex_core::FlowNodeKind::Weather { config } => format!(
            "{:.2}, {:.2} · {} min",
            config.latitude, config.longitude, config.interval_min
        ),
        pnex_core::FlowNodeKind::MemoryRead { config } => match config.keys.as_slice() {
            [] => "—".into(),
            [one] => one.clone(),
            [first, rest @ ..] => format!("{first} +{}", rest.len()),
        },
        pnex_core::FlowNodeKind::Anomaly { config } => {
            predict_subtitle(config.method.wire(), &config.key)
        }
        pnex_core::FlowNodeKind::Forecast { config } => {
            let base = predict_subtitle(config.model.wire(), &config.key);
            match config.threshold {
                Some(t) if config.direction == pnex_core::predictive::BreachDirection::Below => {
                    format!("{base} · ≤{t}")
                }
                Some(t) => format!("{base} · ≥{t}"),
                None => base,
            }
        }
        pnex_core::FlowNodeKind::Debug { .. } => "debug".into(),
    }
}
