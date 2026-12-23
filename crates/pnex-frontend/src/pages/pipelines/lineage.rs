//! The Lineage mode of a pipeline's page (pipeline-observation.md §3.16, D1089): what
//! the pipeline reads, its steps, and what depends on it, one level each
//! way. A pipeline of the downstream opens its own downstream beside it.

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::pipelines::{
    LineageDirection, LineageEdge, LineageKind, LineageNode, ObjectLineage, PipelineState,
};

use crate::api;
use crate::api::error_i18n::localize;
use crate::app::Route;
use crate::components::editor_shell::palette::IconView;
use crate::components::editor_shell::PaletteIcon;
use crate::components::graph_style::Family;
use crate::components::ontology::short_time;
use crate::components::ui::{BTN_SECONDARY_SM, FIELD_HELP, PANEL};

/// Downstream neighbors on one page.
const PAGE: usize = 8;
/// Height of one row of the graph, in pixels: a box (about 76 px) and a gap.
const ROW: f64 = 88.0;
/// Width of a neighbor box.
const BOX: f64 = 250.0;
/// Left edges of the columns: upstream, center, downstream, its downstream.
const X_UP: f64 = 0.0;
const X_CENTER: f64 = 330.0;
const CENTER_W: f64 = 440.0;
const X_DOWN: f64 = 850.0;
const X_NEXT: f64 = 1180.0;
const WIDTH: f64 = 1430.0;

/// Sorts of neighbor, in the order a column lists them.
const ORDER: [LineageKind; 5] = [
    LineageKind::Source,
    LineageKind::Table,
    LineageKind::Type,
    LineageKind::Pipeline,
    LineageKind::Flow,
];

fn kind_label(k: LineageKind) -> String {
    match k {
        LineageKind::Source => t!("pipe-lineage-kind-source"),
        LineageKind::Pipeline => t!("pipe-lineage-kind-pipeline"),
        LineageKind::Table => t!("pipe-lineage-kind-table"),
        LineageKind::Type => t!("pipe-lineage-kind-type"),
        LineageKind::Flow => t!("pipe-lineage-kind-flow"),
    }
    .to_string()
}

/// Icon and family of a neighbor's tile, as in the other graphs (D1111).
fn kind_icon(n: &LineageNode) -> (PaletteIcon, Family) {
    match n.kind {
        LineageKind::Source if n.node.starts_with("source:connector:") => {
            (PaletteIcon::Database, Family::Source)
        }
        LineageKind::Source => (PaletteIcon::Globe, Family::Source),
        LineageKind::Pipeline => (PaletteIcon::Layers, Family::Transform),
        LineageKind::Table => (PaletteIcon::Database, Family::Data),
        LineageKind::Type => (PaletteIcon::Shapes, Family::Data),
        LineageKind::Flow => (PaletteIcon::Workflow, Family::Action),
    }
}

/// The page of a neighbor; a source has none.
fn route_of(node: &str) -> Option<Route> {
    let (kind, id) = node.split_once(':')?;
    Some(match kind {
        "flow" => Route::Flows { id: id.to_string() },
        "table" => Route::PipelineTable { id: id.to_string() },
        "type" => Route::OntologyType {
            type_key: id.to_string(),
        },
        "pipeline" => match id.split_once('/') {
            Some((pack, pipeline)) => Route::PackPipeline {
                pack: pack.to_string(),
                pipeline: pipeline.to_string(),
            },
            None => Route::PipelineStudio { id: id.to_string() },
        },
        _ => return None,
    })
}

/// The dot and the words that say how a neighbor stands.
fn standing(n: &LineageNode) -> (&'static str, String) {
    if let Some(s) = n.pipeline_state {
        let dot = match s {
            PipelineState::UpToDate => "bg-green-600",
            PipelineState::Failed => "bg-red-500",
            PipelineState::Running | PipelineState::CatchingUp => "bg-signal",
            _ => "ring-2 ring-inset ring-slate",
        };
        return (dot, super::progress::state_label(s));
    }
    if n.late == Some(true) {
        return ("bg-amber-400", t!("pipe-table-stale").to_string());
    }
    if n.stopped == Some(true) {
        return (
            "ring-2 ring-inset ring-slate",
            t!("flows-status-stopped").to_string(),
        );
    }
    ("", String::new())
}

/// Every neighbor on one side, by sort then name: the groups' first nodes,
/// completed through `…/neighbors` when a group holds more.
async fn side(
    l: &ObjectLineage,
    dir: LineageDirection,
) -> Result<Vec<LineageNode>, api::error::ApiError> {
    let mut out = Vec::new();
    for k in ORDER {
        let Some(g) = l.groups.iter().find(|g| g.direction == dir && g.kind == k) else {
            continue;
        };
        if (g.nodes.len() as i64) < g.count {
            out.extend(api::pipelines::lineage_neighbors(&l.center.node, dir, k).await?);
        } else {
            out.extend(g.nodes.iter().cloned());
        }
    }
    Ok(out)
}

struct Read {
    lineage: ObjectLineage,
    up: Vec<LineageNode>,
    down: Vec<LineageNode>,
}

async fn read(node: String) -> Result<Read, api::error::ApiError> {
    let lineage = api::pipelines::object_lineage(&node).await?;
    let up = side(&lineage, LineageDirection::Upstream).await?;
    let down = side(&lineage, LineageDirection::Downstream).await?;
    Ok(Read { lineage, up, down })
}

/// Top of the `i`-th of `n` boxes centered in a graph `height` high.
fn top(i: usize, n: usize, height: f64) -> f64 {
    (height - n as f64 * ROW) / 2.0 + i as f64 * ROW + 6.0
}

/// A right-angle link from the right side of one box to the left side of
/// another (design-system.md D1111).
fn curve(ax: f64, ay: f64, bx: f64, by: f64) -> String {
    crate::components::graph_style::link_h((ax, ay), (bx, by))
}

/// `node`: the lineage id of the pipeline (`pipeline:<ref>`); `steps`: its
/// step kinds, in order.
#[component]
pub(super) fn LineageView(node: String, steps: Vec<String>) -> Element {
    let node = use_signal(|| node);
    let mut page = use_signal(|| 0usize);
    let mut picked = use_signal(|| None::<String>);
    let lineage = use_resource(move || async move { read(node()).await });
    let next = use_resource(move || async move {
        match picked() {
            Some(n) => Some(read(n).await),
            None => None,
        }
    });
    let r = match &*lineage.read() {
        None => {
            return rsx! {
                p { class: "p-5 {FIELD_HELP}", {t!("pipe-progress-loading")} }
            }
        }
        Some(Err(e)) => {
            return rsx! {
                p { class: "p-5 text-sm text-alarm", {localize(e)} }
            }
        }
        Some(Ok(r)) => (r.lineage.clone(), r.up.clone(), r.down.clone()),
    };
    let (l, up, down) = r;
    let pages = down.len().div_ceil(PAGE).max(1);
    let at = page().min(pages - 1);
    let shown: Vec<LineageNode> = down.iter().skip(at * PAGE).take(PAGE).cloned().collect();
    // Its downstream shows only while the pipeline is on the page.
    let sel = picked().filter(|p| shown.iter().any(|n| &n.node == p));
    let further: Vec<LineageNode> = match (&sel, &*next.read()) {
        (Some(_), Some(Some(Ok(r)))) => r.down.clone(),
        _ => Vec::new(),
    };
    let further_shown: Vec<LineageNode> = further.iter().take(PAGE).cloned().collect();
    let more = further.len().saturating_sub(PAGE);
    let height = (up.len().max(shown.len()).max(further_shown.len()).max(3) as f64) * ROW;
    let mid = height / 2.0;
    let hidden: i64 = l.groups.iter().map(|g| g.hidden).sum();
    let dash = |e: Option<LineageEdge>| {
        if e == Some(LineageEdge::Trigger) {
            "4 3"
        } else {
            "none"
        }
    };
    let mut edges: Vec<(String, &'static str)> = Vec::new();
    for (i, n) in up.iter().enumerate() {
        let y = top(i, up.len(), height) + 30.0;
        edges.push((curve(X_UP + BOX, y, X_CENTER, mid), dash(n.edge)));
    }
    for (i, n) in shown.iter().enumerate() {
        let y = top(i, shown.len(), height) + 30.0;
        edges.push((curve(X_CENTER + CENTER_W, mid, X_DOWN, y), dash(n.edge)));
    }
    if let Some(i) = sel
        .as_ref()
        .and_then(|s| shown.iter().position(|n| &n.node == s))
    {
        let from = top(i, shown.len(), height) + 30.0;
        for (j, n) in further_shown.iter().enumerate() {
            let y = top(j, further_shown.len(), height) + 30.0;
            edges.push((curve(X_DOWN + BOX, from, X_NEXT, y), dash(n.edge)));
        }
    }
    let (center_dot, center_state) = standing(&l.center);
    let sel_name = sel
        .as_ref()
        .and_then(|s| shown.iter().find(|n| &n.node == s))
        .map(|n| n.name.clone());
    rsx! {
        div {
            class: "flex h-full flex-col gap-3 p-5",
            "data-testid": "pipe-lineage",
            div { class: "flex flex-wrap items-center gap-4 text-sm text-slate",
                p { class: "max-w-[70ch]", {t!("pipe-lineage-intro", name : l.center.name.clone())} }
                div { class: "ml-auto flex items-center gap-4",
                    span { class: "flex items-center gap-2",
                        svg { width: "24", height: "6", "aria-hidden": "true",
                            path {
                                d: "M0 3h24",
                                stroke: "currentColor",
                                "stroke-width": "1.5",
                            }
                        }
                        {t!("pipe-lineage-data")}
                    }
                    span { class: "flex items-center gap-2",
                        svg { width: "24", height: "6", "aria-hidden": "true",
                            path {
                                d: "M0 3h24",
                                stroke: "currentColor",
                                "stroke-width": "1.5",
                                "stroke-dasharray": "4 3",
                            }
                        }
                        {t!("pipe-lineage-trigger")}
                    }
                }
            }
            div { class: "{PANEL} overflow-auto",
                div {
                    class: "grid px-6 pt-4 text-xs text-slate",
                    style: "grid-template-columns: {BOX}px 80px {CENTER_W}px 80px {BOX}px 80px {BOX}px; width: {WIDTH}px",
                    span { {t!("pipe-lineage-upstream")} }
                    span {}
                    span { class: "text-center", {t!("pipe-lineage-center")} }
                    span {}
                    span { {t!("pipe-lineage-downstream")} }
                    span {}
                    if let Some(name) = sel_name.clone() {
                        span { class: "truncate", {t!("pipe-lineage-downstream-of", name : name)} }
                    }
                }
                div {
                    class: "relative mx-6 my-2",
                    style: "width: {WIDTH}px; height: {height}px",
                    svg {
                        class: "absolute inset-0 text-slate",
                        width: "{WIDTH}",
                        height: "{height}",
                        "aria-hidden": "true",
                        for (i, (d, dashes)) in edges.into_iter().enumerate() {
                            path {
                                key: "{i}",
                                d: "{d}",
                                fill: "none",
                                stroke: "currentColor",
                                "stroke-width": "1.5",
                                "stroke-dasharray": "{dashes}",
                            }
                        }
                    }
                    div {
                        class: "absolute box-border rounded-lg border-2 border-signal bg-signal-soft px-4 py-3",
                        style: "left: {X_CENTER}px; top: {mid - 50.0}px; width: {CENTER_W}px",
                        div { class: "flex items-center gap-2",
                            span { class: "inline-block h-2.5 w-2.5 shrink-0 rounded-full {center_dot}" }
                            span { class: "min-w-0 truncate font-semibold", "{l.center.name}" }
                            span { class: "ml-auto shrink-0 text-xs text-slate", "{center_state}" }
                        }
                        if let Some(r) = &l.last_run {
                            p {
                                class: "mt-1 text-xs text-slate",
                                "data-testid": "pipe-lineage-last-run",
                                {t!("pipe-lineage-last-run", at : short_time(& r.started_at), rows : r.rows)}
                            }
                        }
                        if !steps.is_empty() {
                            ol { class: "mt-3 flex flex-wrap items-center gap-1",
                                for (i, s) in steps.iter().enumerate() {
                                    li {
                                        key: "{i}",
                                        class: "rounded-md border border-line bg-surface px-2 py-0.5 font-mono text-xs text-slate",
                                        "{s}"
                                    }
                                }
                            }
                        }
                    }
                    for (i, n) in up.iter().enumerate() {
                        NodeBox {
                            key: "{n.node}",
                            n: n.clone(),
                            x: X_UP,
                            reads: false,
                            y: top(i, up.len(), height),
                            pressed: None,
                            on_pick: None,
                        }
                    }
                    for (i, n) in shown.iter().enumerate() {
                        NodeBox {
                            key: "{n.node}",
                            n: n.clone(),
                            x: X_DOWN,
                            reads: true,
                            y: top(i, shown.len(), height),
                            pressed: (n.kind == LineageKind::Pipeline).then(|| sel.as_deref() == Some(n.node.as_str())),
                            on_pick: (n.kind == LineageKind::Pipeline)
                                .then(|| {
                                    let id = n.node.clone();
                                    EventHandler::new(move |_: ()| {
                                        let again = picked.peek().as_deref() == Some(id.as_str());
                                        picked.set(if again { None } else { Some(id.clone()) });
                                    })
                                }),
                        }
                    }
                    for (i, n) in further_shown.iter().enumerate() {
                        NodeBox {
                            key: "next-{n.node}",
                            n: n.clone(),
                            x: X_NEXT,
                            reads: true,
                            y: top(i, further_shown.len(), height),
                            pressed: None,
                            on_pick: None,
                        }
                    }
                }
                // The pager and the counts; no empty bar when there is none.
                if down.len() > PAGE || more > 0 || hidden > 0 || (up.is_empty() && down.is_empty()) {
                    div {
                        class: "flex flex-wrap items-center gap-2 border-t border-line px-6 py-3 text-sm text-slate",
                        style: "width: {WIDTH}px",
                        if down.len() > PAGE {
                            span { style: "margin-left: {X_DOWN - 110.0}px",
                                {
                                    t!(
                                        "pipe-lineage-page", from : at * PAGE + 1, to : at * PAGE + shown.len(),
                                        total : down.len()
                                    )
                                }
                            }
                            button {
                                class: BTN_SECONDARY_SM,
                                r#type: "button",
                                disabled: at == 0,
                                onclick: move |_| page.set(at.saturating_sub(1)),
                                {t!("pagination-previous")}
                            }
                            button {
                                class: BTN_SECONDARY_SM,
                                r#type: "button",
                                disabled: at + 1 >= pages,
                                onclick: move |_| page.set(at + 1),
                                {t!("pagination-next")}
                            }
                        }
                        if more > 0 {
                            span { {t!("pipe-lineage-more", count : more)} }
                        }
                        if hidden > 0 {
                            span { "data-testid": "pipe-lineage-hidden",
                                {t!("pipe-lineage-hidden", count : hidden)}
                            }
                        }
                        if up.is_empty() && down.is_empty() && hidden == 0 {
                            span { {t!("pipe-lineage-none")} }
                        }
                    }
                }
            }
        }
    }
}

/// A neighbor: its sort, its name and how it stands. `on_pick`: a pipeline
/// of the downstream, which opens its own downstream. Any other neighbor
/// with a page links to it.
#[component]
fn NodeBox(
    n: LineageNode,
    x: f64,
    y: f64,
    /// Downstream: its `via` are Tables it reads; upstream, Tables it writes.
    reads: bool,
    pressed: Option<bool>,
    on_pick: Option<EventHandler<()>>,
) -> Element {
    let (dot, state) = standing(&n);
    // The Tables an edge goes through say more than the state the dot shows.
    let words = match (n.via.is_empty(), reads) {
        (true, _) => state.clone(),
        (false, true) => t!("pipe-lineage-reads", tables : n.via.join(", ")).to_string(),
        (false, false) => t!("pipe-lineage-writes", tables : n.via.join(", ")).to_string(),
    };
    let on = pressed == Some(true);
    let ring = if on {
        "border-signal ring-4 ring-signal-soft"
    } else {
        ""
    };
    let mono = if n.kind == LineageKind::Table {
        "font-mono"
    } else {
        ""
    };
    let (icon, family) = kind_icon(&n);
    let tile = family.tile_class();
    let body = rsx! {
        span { class: "flex h-7 w-7 shrink-0 items-center justify-center rounded-md {tile}",
            IconView { icon, class: "h-4 w-4".to_string() }
        }
        span { class: "flex min-w-0 flex-1 flex-col gap-0.5",
            span { class: "text-xs text-slate", {kind_label(n.kind)} }
            span { class: "flex min-w-0 items-center gap-2 font-medium",
                if !dot.is_empty() {
                    span { class: "inline-block h-2.5 w-2.5 shrink-0 rounded-full {dot}" }
                }
                span { class: "min-w-0 truncate {mono}", title: "{n.name}", "{n.name}" }
            }
            span {
                class: "min-h-4 truncate text-xs text-slate",
                title: "{state}",
                "{words}"
            }
        }
    };
    let class = format!(
        "absolute box-border flex items-center gap-3 border border-line bg-surface px-3 py-2 text-left rounded-lg {ring}"
    );
    let style = format!("left: {x}px; top: {y}px; width: {BOX}px");
    match on_pick {
        // The card shows the pipeline's own downstream; the corner link opens
        // its page.
        Some(pick) => rsx! {
            button {
                class: "{class} cursor-pointer pr-9 hover:border-signal focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-signal",
                style: "{style}",
                r#type: "button",
                "aria-pressed": on,
                "data-testid": "pipe-lineage-node",
                onclick: move |_| pick.call(()),
                {body}
            }
            if let Some(to) = route_of(&n.node) {
                Link {
                    class: "absolute flex h-7 w-7 items-center justify-center rounded-md text-slate hover:bg-signal-soft hover:text-ink focus-visible:outline-2 focus-visible:outline-signal",
                    style: "left: {x + BOX - 34.0}px; top: {y + 8.0}px",
                    title: t!("pipe-lineage-open", name : n.name.clone()).to_string(),
                    "aria-label": t!("pipe-lineage-open", name : n.name.clone()).to_string(),
                    "data-testid": "pipe-lineage-open",
                    to,
                    crate::components::icons::ExternalLink { class: "h-4 w-4" }
                }
            }
        },
        None => match route_of(&n.node) {
            Some(to) => rsx! {
                Link {
                    class: "{class} hover:border-signal focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-signal",
                    style: "{style}",
                    "data-testid": "pipe-lineage-node",
                    to,
                    {body}
                }
            },
            None => rsx! {
                div {
                    class: "{class}",
                    style: "{style}",
                    "data-testid": "pipe-lineage-node",
                    {body}
                }
            },
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_neighbor_links_to_its_page() {
        assert_eq!(
            route_of("pipeline:prospecting_b2b/my_connections"),
            Some(Route::PackPipeline {
                pack: "prospecting_b2b".into(),
                pipeline: "my_connections".into(),
            })
        );
        assert_eq!(
            route_of("pipeline:42"),
            Some(Route::PipelineStudio { id: "42".into() })
        );
        assert_eq!(route_of("flow:63"), Some(Route::Flows { id: "63".into() }));
        assert_eq!(route_of("source:host:www.example.com"), None);
    }
}
