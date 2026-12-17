//! The Story view with bundles (cases.md §3.13): each member that gathers
//! others is a band, open or closed, where their threads run while the link
//! holds; the other actors run free under the bands.

use std::collections::{HashMap, HashSet};

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::ontology::api::{CaseWorkspace, LinkView, ObjectRef};

use super::bundles::{self, Hold, Plan, PlanInput, HEADER};
use super::story::{actors, COL_W, LEFT, TOP};
use super::{model, timeline::actor_color, Sel, Ws};
use crate::components::ontology::TypeIcon;
use crate::state::roles;

/// A compact select, for the bar over the drawing.
const SELECT: &str = "max-w-64 rounded-md border border-line-strong bg-surface px-2 py-1 text-sm text-ink focus:border-signal focus:outline-none";

/// Everything the drawing needs, computed once per render.
pub(super) struct Story {
    pub plan: Plan,
    /// Threads in plan order, then the bundles in plan order.
    pub threads: Vec<ObjectRef>,
    pub bundles: Vec<ObjectRef>,
    /// Event columns: the event and the members it involves.
    pub columns: Vec<(String, String, i64, HashSet<String>)>,
    /// Members that may run in several bundles, with them (pins).
    pub choices: Vec<(ObjectRef, Vec<ObjectRef>)>,
    /// Types met in the bundles, hidden or not.
    pub types: Vec<String>,
}

/// The holds of the case, kept to its members.
pub(super) fn case_holds(w: &CaseWorkspace, relations: &[LinkView]) -> Vec<Hold> {
    bundles::holds(relations, &w.contained, roles::bundle_end)
}

pub(super) fn compute(
    w: &CaseWorkspace,
    holds: &[Hold],
    story: &pnex_core::ontology::api::StoryLayout,
    show_all: bool,
) -> Story {
    let mut refs: HashMap<String, ObjectRef> = HashMap::new();
    for e in &w.events {
        for a in &e.attachments {
            refs.insert(a.object.id.clone(), a.object.clone());
        }
    }
    for o in &w.undated {
        refs.insert(o.id.clone(), o.clone());
    }
    let dated: Vec<_> = w
        .events
        .iter()
        .filter_map(|e| Some((e, model::span(&e.event)?.0)))
        .collect();
    let involved = |id: &str| {
        dated
            .iter()
            .any(|(e, _)| e.attachments.iter().any(|a| a.object.id == id))
    };
    let containers: HashSet<&str> = holds.iter().map(|h| h.container.as_str()).collect();
    let mut types: Vec<String> = Vec::new();
    let mut threads: Vec<String> = Vec::new();
    for h in holds {
        let Some(o) = refs.get(&h.member) else {
            continue;
        };
        if containers.contains(o.id.as_str()) || !involved(&o.id) {
            continue;
        }
        if !types.contains(&o.type_key) {
            types.push(o.type_key.clone());
        }
        if !story.hidden.contains(&o.type_key) && !threads.contains(&o.id) {
            threads.push(o.id.clone());
        }
    }
    let free = actors(w);
    let cap = if show_all {
        usize::MAX
    } else {
        super::story::TOP_ACTORS
    };
    for (o, _) in free.iter().take(cap) {
        if !containers.contains(o.id.as_str()) && !threads.contains(&o.id) {
            threads.push(o.id.clone());
        }
    }
    let times: Vec<i64> = dated.iter().map(|(_, t)| *t).collect();
    let mut all: Vec<String> = refs
        .keys()
        .filter(|k| containers.contains(k.as_str()))
        .cloned()
        .collect();
    all.sort();
    let allowed: HashSet<String> = all.iter().cloned().collect();
    // The bundles a thread runs in, in order of first use, then their parents.
    let mut order: Vec<String> = Vec::new();
    for &t in &times {
        for th in &threads {
            if let Some(b) = bundles::holder_at(holds, th, t, &allowed, &story.pins) {
                if !order.contains(&b) {
                    order.push(b);
                }
            }
        }
    }
    let parent = bundles::nest(&all, holds, &story.pins);
    let mut i = 0;
    while i < order.len() {
        if let Some(p) = parent.get(&order[i]) {
            if !order.contains(p) {
                order.push(p.clone());
            }
        }
        i += 1;
    }
    let closed: HashSet<String> = story.closed.iter().cloned().collect();
    let plan = bundles::plan(&PlanInput {
        threads: &threads,
        times: &times,
        bundles: &order,
        parent: &parent,
        holds,
        pins: &story.pins,
        closed: &closed,
    });
    let pick = |id: &String| refs.get(id).cloned();
    let drawn: HashSet<String> = order.iter().cloned().collect();
    let choices = threads
        .iter()
        .filter_map(|th| {
            let hs = bundles::holders(holds, th, &drawn);
            if hs.len() < 2 {
                return None;
            }
            Some((pick(th)?, hs.iter().filter_map(pick).collect()))
        })
        .collect();
    Story {
        threads: threads.iter().filter_map(pick).collect(),
        bundles: plan.bands.iter().filter_map(|b| pick(&b.id)).collect(),
        columns: dated
            .iter()
            .map(|(e, t)| {
                let on = e.attachments.iter().map(|a| a.object.id.clone()).collect();
                (e.event.id.clone(), e.event.title.clone(), *t, on)
            })
            .collect(),
        plan,
        choices,
        types,
    }
}

/// Colour of band `i`: after the threads, so a band and a thread rarely match.
fn band_color(threads: usize, i: usize) -> &'static str {
    actor_color(threads + i)
}

/// Icon of a type in a white tile, centred on `(cx, cy)`.
#[component]
pub(super) fn Tile(cx: f64, cy: f64, icon: String, color: &'static str) -> Element {
    rsx! {
        circle {
            cx: "{cx}",
            cy: "{cy}",
            r: "11",
            class: "fill-surface",
            stroke: color,
            stroke_width: "1.5",
        }
        svg {
            x: "{cx - 7.0}",
            y: "{cy - 7.0}",
            width: "14",
            height: "14",
            color,
            TypeIcon { icon, class: String::new() }
        }
    }
}

#[component]
pub(super) fn BundledStory(workspace: CaseWorkspace, holds: Vec<Hold>, show_all: bool) -> Element {
    let ws = use_context::<Ws>();
    let local = (ws.local_time)();
    let story = (ws.layout)().map(|l| l.story).unwrap_or_default();
    let s = compute(&workspace, &holds, &story, show_all);
    let n = s.columns.len();
    let x = |c: usize| LEFT + c as f64 * COL_W;
    let width = x(n + 1) + 40.0 + END_LABEL;
    let ends = x(n + 1) + 40.0;
    let moved: Vec<Vec<Move>> = (0..s.threads.len()).map(|t| moves(&s, &holds, t)).collect();
    let paths: Vec<String> = (0..s.threads.len())
        .map(|t| {
            let ys: Vec<f64> = s.plan.ys[t].iter().map(|y| TOP + y).collect();
            path(&ys, &moved[t])
        })
        .collect();
    let base = TOP + s.plan.height;
    let height = base + super::story::BOTTOM;
    let selected = match (ws.sel)() {
        Sel::Object(id) => Some(id),
        _ => None,
    };
    // The thread under the pointer, else the selected one, stands out.
    let mut hovered = use_signal(|| None::<usize>);
    let focus = hovered().or_else(|| {
        s.threads
            .iter()
            .position(|o| selected.as_deref() == Some(o.id.as_str()))
    });
    let toggle = move |id: String| {
        ws.save_layout(move |l| {
            let closed = &mut l.story.closed;
            match closed.iter().position(|c| *c == id) {
                Some(i) => {
                    closed.remove(i);
                }
                None => closed.push(id),
            }
        });
    };
    // In history, the columns already passed.
    let passed = if (ws.history)() {
        let t = ws.at();
        s.columns.iter().take_while(|c| c.2 <= t).count()
    } else {
        n
    };
    let met = |id: &String| s.columns[..passed].iter().any(|c| c.3.contains(id));
    let style = if passed < n {
        super::story::clip(passed, base)
    } else {
        String::new()
    };
    rsx! {
        StoryBar { types: s.types.clone(), choices: s.choices.clone() }
        svg {
            style: "{style}",
            width: "{width}",
            height: "{height}",
            view_box: "0 0 {width} {height}",
            role: "img",
            "aria-label": t!("cw-story"),
            "data-testid": "case-story-bundles",
            for (c, (id, title, at, _)) in s.columns.iter().enumerate() {
                g { key: "c{id}",
                    line {
                        x1: "{x(c + 1)}",
                        y1: "{TOP - 34.0}",
                        x2: "{x(c + 1)}",
                        y2: "{base + 20.0}",
                        class: "stroke-line",
                        stroke_dasharray: "2 4",
                    }
                    text {
                        x: "{x(c + 1)}",
                        y: "{TOP - 42.0}",
                        text_anchor: "middle",
                        class: "fill-slate text-xs font-mono",
                        {super::story::day_month(&model::day(*at, local))}
                    }
                    // The year where it changes: the columns are in order, not to scale.
                    if c == 0
                        || model::day(*at, local).get(0..4)
                            != model::day(s.columns[c - 1].2, local).get(0..4)
                    {
                        text {
                            x: "{x(c + 1)}",
                            y: "{TOP - 58.0}",
                            text_anchor: "middle",
                            class: "fill-ink text-xs font-mono font-semibold",
                            {model::day(*at, local).get(0..4).unwrap_or("").to_string()}
                        }
                    }
                    if c > 0 && *at - s.columns[c - 1].2 > 60 * 86_400_000 {
                        text {
                            x: "{x(c + 1) - COL_W / 2.0}",
                            y: "{TOP - 26.0}",
                            text_anchor: "middle",
                            class: "fill-slate text-xs italic",
                            {model::TimeBase::Wall { local }.span_text(*at - s.columns[c - 1].2)}
                        }
                    }
                    text {
                        transform: "translate({x(c + 1) + 3.0} {base + 34.0}) rotate(38)",
                        class: "fill-slate text-xs cursor-pointer hover:fill-ink",
                        onclick: {
                            let id = id.clone();
                            move |_| ws.pick_event(id.clone())
                        },
                        title { "{title}" }
                        {model::short(title, 34)}
                    }
                }
            }
            for (i, (band, o)) in s.plan.bands.iter().zip(&s.bundles).enumerate().filter(|(_, (b, _))| !b.hidden) {
                g { key: "b{o.id}",
                    rect {
                        x: "{x(0) - 56.0 + band.depth as f64 * 6.0}",
                        y: "{TOP + band.top}",
                        width: "{ends - x(0) + 30.0 - band.depth as f64 * 12.0}",
                        height: "{band.bottom - band.top}",
                        rx: "{HEADER / 2.0}",
                        fill: band_color(s.threads.len(), i),
                        fill_opacity: if band.closed { "0.14" } else { "0.07" },
                        stroke: band_color(s.threads.len(), i),
                        stroke_opacity: "0.4",
                    }
                    if band.closed {
                        line {
                            x1: "{x(0) - 40.0}",
                            y1: "{TOP + band.top + HEADER / 2.0}",
                            x2: "{ends - 40.0}",
                            y2: "{TOP + band.top + HEADER / 2.0}",
                            stroke: band_color(s.threads.len(), i),
                            stroke_width: "2",
                        }
                    }
                }
            }
            for (t, o) in s.threads.iter().enumerate() {
                g {
                    key: "t{o.id}",
                    class:
                    if met(&o.id) {
                        "cursor-pointer transition-opacity duration-150"
                    } else {
                        "hidden"
                    },
                    opacity: if focus.is_some_and(|f| f != t) { "0.25" } else { "1" },
                    onmouseenter: move |_| hovered.set(Some(t)),
                    onmouseleave: move |_| hovered.set(None),
                    onclick: {
                        let id = o.id.clone();
                        move |_| {
                            let mut sel = ws.sel;
                            sel.set(Sel::Object(id.clone()));
                        }
                    },
                    path {
                        d: "{paths[t]}",
                        fill: "none",
                        class: "stroke-surface",
                        stroke_width: "8",
                        stroke_linecap: "round",
                    }
                    path {
                        d: "{paths[t]}",
                        fill: "none",
                        stroke: actor_color(t),
                        stroke_width: if selected.as_deref() == Some(o.id.as_str()) { "5" } else { "3" },
                        stroke_linecap: "round",
                    }
                    // A wide invisible stroke: easy to hit with a finger.
                    path {
                        d: "{paths[t]}",
                        fill: "none",
                        stroke: "transparent",
                        stroke_width: "18",
                    }
                    // In a closed band from the start: the band's name stands for it.
                    if !in_closed(&s, t, 0) {
                        Tile {
                            cx: x(0) - 40.0,
                            cy: TOP + s.plan.ys[t][0],
                            icon: roles::icon(&o.type_key),
                            color: actor_color(t),
                        }
                        text {
                            x: "{x(0) - 58.0}",
                            y: "{TOP + s.plan.ys[t][0] + 4.0}",
                            text_anchor: "end",
                            class: "fill-ink text-sm",
                            {model::short(&o.title, 26)}
                        }
                    }
                    for (k, _) in s.columns
                        .iter()
                        .enumerate()
                        .filter(|(k, c)| c.3.contains(&o.id) && !in_closed(&s, t, *k))
                    {
                        circle {
                            key: "{k}",
                            cx: "{x(k + 1)}",
                            cy: "{TOP + s.plan.ys[t][k + 1]}",
                            r: "5",
                            class: "fill-surface",
                            stroke: actor_color(t),
                            stroke_width: "3",
                        }
                    }
                    // The name again at the end: a thread that left its band stays readable.
                    if n > 0 && !in_closed(&s, t, n - 1) {
                        text {
                            x: "{ends + 8.0}",
                            y: "{TOP + s.plan.ys[t][n + 1] + 4.0}",
                            class: "text-sm font-medium",
                            fill: actor_color(t),
                            {model::short(&o.title, 22)}
                        }
                    }
                    // Joining or leaving a bundle, on the step, with the link's date.
                    for m in moved[t].iter() {
                        text {
                            key: "m{m.k}",
                            x: "{x(m.k + 1) + (m.at * COL_W).clamp(COL_W * 0.36, COL_W * 0.64)}",
                            y: "{TOP + s.plan.ys[t][m.k + 1].min(s.plan.ys[t][m.k + 2]) - 8.0}",
                            text_anchor: "middle",
                            class: "text-xs font-mono stroke-surface",
                            fill: actor_color(t),
                            stroke_width: "3",
                            paint_order: "stroke",
                            title {
                                {
                                    [
                                        m
                                            .left
                                            .as_deref()
                                            .map(|b| t!("cw-story-leaves", name : name_of(& s, Some(b)))),
                                        m
                                            .joined
                                            .as_deref()
                                            .map(|b| t!("cw-story-joins", name : name_of(& s, Some(b)))),
                                    ]
                                        .into_iter()
                                        .flatten()
                                        .chain([full_day(&model::day(m.when, local))])
                                        .collect::<Vec<_>>()
                                        .join(" · ")
                                }
                            }
                            {short_day(&model::day(m.when, local))}
                        }
                    }
                }
            }
            // A closed band's line goes over the threads it holds.
            for (i, band) in s.plan.bands.iter().enumerate().filter(|(_, b)| b.closed && !b.hidden) {
                line {
                    key: "c{i}",
                    x1: "{x(0) - 20.0}",
                    y1: "{TOP + band.top + HEADER / 2.0}",
                    x2: "{ends - 40.0}",
                    y2: "{TOP + band.top + HEADER / 2.0}",
                    stroke: band_color(s.threads.len(), i),
                    stroke_width: "6",
                    stroke_linecap: "round",
                }
            }
            // Name, icon and toggle over the threads: a closed band's threads run under them.
            for (i, (band, o)) in s.plan.bands.iter().zip(&s.bundles).enumerate().filter(|(_, (b, _))| !b.hidden) {
                g { key: "h{o.id}",
                    Tile {
                        cx: x(0) - 40.0,
                        cy: TOP + band.top + HEADER / 2.0,
                        icon: roles::icon(&o.type_key),
                        color: band_color(s.threads.len(), i),
                    }
                    text {
                        x: "{x(0) - 58.0}",
                        y: "{TOP + band.top + HEADER / 2.0 + 4.0}",
                        text_anchor: "end",
                        class: "fill-ink text-sm font-semibold cursor-pointer",
                        onclick: {
                            let id = o.id.clone();
                            move |_| {
                                let mut sel = ws.sel;
                                sel.set(Sel::Object(id.clone()));
                            }
                        },
                        {model::short(&o.title, 26)}
                    }
                    g {
                        role: "button",
                        tabindex: "0",
                        class: "cursor-pointer outline-none focus-visible:outline-2 focus-visible:outline-signal",
                        "aria-label": t!("cw-story-bundle-toggle", name : o.title.clone()),
                        "aria-expanded": "{!band.closed}",
                        onclick: {
                            let id = o.id.clone();
                            move |_| toggle(id.clone())
                        },
                        onkeydown: {
                            let id = o.id.clone();
                            move |e: KeyboardEvent| {
                                if e.key() == Key::Named(NamedKey::Enter)
                                    || e.key() == Key::Character(" ".into())
                                {
                                    toggle(id.clone());
                                }
                            }
                        },
                        rect {
                            x: "{ends - 64.0}",
                            y: "{TOP + band.top + 3.0}",
                            width: "24",
                            height: "24",
                            rx: "6",
                            class:
                            if band.closed {
                                "fill-surface stroke-line"
                            } else {
                                "fill-transparent hover:fill-ground"
                            },
                        }
                        path {
                            d:
                            if band.closed {
                                format!("M {} {} l 5 5 l 5 -5", ends - 57.0, TOP + band.top + 13.0)
                            } else {
                                format!("M {} {} l 5 -5 l 5 5", ends - 57.0, TOP + band.top + 18.0)
                            },
                            fill: "none",
                            class: "stroke-slate",
                            stroke_width: "2",
                            stroke_linecap: "round",
                        }
                    }
                }
            }
            // What the bundle itself does, and what its hidden threads do
            // when it is closed: one mark per event.
            for (i, (band, o)) in s.plan.bands.iter().zip(&s.bundles).enumerate().filter(|(_, (b, _))| !b.hidden) {
                for (k, _) in s.columns.iter().enumerate() {
                    if let Some(count) = Some(on_band(&s, i, k, &o.id)).filter(|c| *c > 0) {
                        g { key: "s{o.id}-{k}",
                            if !band.closed {
                                circle {
                                    cx: "{x(k + 1)}",
                                    cy: "{TOP + band.top + HEADER / 2.0}",
                                    r: "5",
                                    class: "fill-surface",
                                    stroke: band_color(s.threads.len(), i),
                                    stroke_width: "2.5",
                                }
                            } else {
                                rect {
                                    x: "{x(k + 1) - 11.0}",
                                    y: "{TOP + band.top + HEADER / 2.0 - 8.0}",
                                    width: "22",
                                    height: "16",
                                    rx: "8",
                                    class: "fill-surface",
                                    stroke: band_color(s.threads.len(), i),
                                    stroke_width: "1.5",
                                }
                                text {
                                    x: "{x(k + 1)}",
                                    y: "{TOP + band.top + HEADER / 2.0 + 4.0}",
                                    text_anchor: "middle",
                                    class: "fill-ink text-xs font-semibold",
                                    "{count}"
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Room on the right for each thread's name at its end.
const END_LABEL: f64 = 200.0;

/// A thread moving from one bundle to another between columns `k` and
/// `k + 1`: the date the link opened or closed, and where it falls in the gap.
struct Move {
    k: usize,
    at: f64,
    when: i64,
    left: Option<String>,
    joined: Option<String>,
}

fn moves(s: &Story, holds: &[Hold], t: usize) -> Vec<Move> {
    let id = &s.threads[t].id;
    (0..s.columns.len().saturating_sub(1))
        .filter_map(|k| {
            let (a, b) = (&s.plan.at[t][k], &s.plan.at[t][k + 1]);
            if a == b {
                return None;
            }
            let (t0, t1) = (s.columns[k].2, s.columns[k + 1].2);
            let when = holds
                .iter()
                .filter(|h| &h.member == id)
                .flat_map(|h| {
                    let left = h.to.filter(|_| a.as_ref() == Some(&h.container));
                    let joined = h.from.filter(|_| b.as_ref() == Some(&h.container));
                    [left, joined]
                })
                .flatten()
                .find(|w| t0 < *w && *w <= t1)?;
            Some(Move {
                k,
                at: ((when - t0) as f64 / (t1 - t0).max(1) as f64).clamp(0.25, 0.75),
                when,
                left: a.clone(),
                joined: b.clone(),
            })
        })
        .collect()
}

/// A thread through its column positions: each step sits where its move
/// falls in the gap (the middle when nothing dates it).
fn path(ys: &[f64], moves: &[Move]) -> String {
    let x = |c: usize| LEFT + c as f64 * COL_W;
    let mut d = format!("M {} {} L {} {}", x(0) - 40.0, ys[0], x(0), ys[0]);
    for c in 1..ys.len() {
        let f = moves.iter().find(|m| m.k + 2 == c).map_or(0.5, |m| m.at);
        let (m, h) = (x(c - 1) + f * COL_W, COL_W / 4.0);
        let (y0, y1) = (ys[c - 1], ys[c]);
        d.push_str(&format!(
            " L {} {y0} C {m} {y0}, {m} {y1}, {} {y1} L {} {y1}",
            m - h,
            m + h,
            x(c)
        ));
    }
    d
}

/// `dd/mm/yy` of a `yyyy-mm-dd` day: it fits between two columns.
fn short_day(day: &str) -> String {
    format!(
        "{}/{}",
        super::story::day_month(day),
        day.get(2..4).unwrap_or("")
    )
}

/// `dd/mm/yyyy` of a `yyyy-mm-dd` day.
fn full_day(day: &str) -> String {
    format!(
        "{}/{}",
        super::story::day_month(day),
        day.get(0..4).unwrap_or("")
    )
}

/// Thread `t` runs on a closed band's line at column `k`.
fn in_closed(s: &Story, t: usize, k: usize) -> bool {
    s.plan.at[t][k].as_ref().is_some_and(|id| {
        s.plan
            .bands
            .iter()
            .find(|b| &b.id == id)
            .is_some_and(|b| b.closed)
    })
}

/// Marks on band `i` at column `k`: the bundle itself in the event, and,
/// closed, each of its threads in it.
fn on_band(s: &Story, i: usize, k: usize, id: &str) -> usize {
    let band = &s.plan.bands[i];
    let on = &s.columns[k].3;
    let line = band.top + HEADER / 2.0;
    let own = usize::from(on.contains(id));
    if !band.closed {
        return own;
    }
    own + s
        .threads
        .iter()
        .enumerate()
        .filter(|(t, o)| on.contains(&o.id) && in_closed(s, *t, k) && s.plan.ys[*t][k + 1] == line)
        .count()
}

fn name_of(s: &Story, id: Option<&str>) -> String {
    s.bundles
        .iter()
        .find(|o| Some(o.id.as_str()) == id)
        .map(|o| o.title.clone())
        .unwrap_or_default()
}

/// Bundles by belonging, or threads only (D1134).
#[component]
pub(super) fn BundlesChoice() -> Element {
    let ws = use_context::<Ws>();
    let flat = (ws.layout)().is_some_and(|l| l.story.flat);
    rsx! {
        label { class: "flex items-center gap-2 text-sm text-slate",
            {t!("cw-story-bundles")}
            select {
                class: SELECT,
                "data-testid": "case-story-bundles-choice",
                onchange: move |e| {
                    let flat = e.value() == "flat";
                    ws.save_layout(move |l| l.story.flat = flat);
                },
                option { value: "belonging", selected: !flat, {t!("cw-story-bundles-on")} }
                option { value: "flat", selected: flat, {t!("cw-story-bundles-off")} }
            }
        }
    }
}

/// Open all, types left out of the bundles, and pins (D1132, D1134).
#[component]
fn StoryBar(types: Vec<String>, choices: Vec<(ObjectRef, Vec<ObjectRef>)>) -> Element {
    let ws = use_context::<Ws>();
    let story = (ws.layout)().map(|l| l.story).unwrap_or_default();
    let names = use_resource(|| async { crate::api::ontology::types().await.unwrap_or_default() });
    let label = move |key: &str| {
        crate::components::ontology::type_label_of(&names.read().clone().unwrap_or_default(), key)
    };
    rsx! {
        div { class: "mb-3 flex flex-wrap items-center gap-x-4 gap-y-2 text-sm",
            BundlesChoice {}
            if !story.closed.is_empty() {
                button {
                    r#type: "button",
                    class: crate::components::ui::BTN_SECONDARY_SM,
                    onclick: move |_| ws.save_layout(|l| l.story.closed.clear()),
                    {t!("cw-story-open-all")}
                }
            }
            if !types.is_empty() {
                div {
                    class: "flex flex-wrap items-center gap-1",
                    role: "group",
                    "aria-label": t!("cw-story-types"),
                    span { class: "text-slate", {t!("cw-story-types")} }
                    for key in types {
                        button {
                            key: "{key}",
                            r#type: "button",
                            "aria-pressed": "{!story.hidden.contains(&key)}",
                            class:
                            if story.hidden.contains(&key) {
                                "rounded-full border border-line px-2 py-0.5 text-slate line-through"
                            } else {
                                "rounded-full border border-line-strong bg-surface px-2 py-0.5 text-ink"
                            },
                            onclick: {
                                let key = key.clone();
                                move |_| {
                                    let key = key.clone();
                                    ws.save_layout(move |l| {
                                        let h = &mut l.story.hidden;
                                        match h.iter().position(|k| *k == key) {
                                            Some(i) => {
                                                h.remove(i);
                                            }
                                            None => h.push(key),
                                        }
                                    });
                                }
                            },
                            {label(&key)}
                        }
                    }
                }
            }
            for (o, holders) in choices {
                label {
                    key: "p{o.id}",
                    class: "flex items-center gap-2 text-slate",
                    {t!("cw-story-pin", name : o.title.clone())}
                    select {
                        class: SELECT,
                        onchange: {
                            let id = o.id.clone();
                            move |e: FormEvent| {
                                let (id, v) = (id.clone(), e.value());
                                ws.save_layout(move |l| {
                                    if v.is_empty() {
                                        l.story.pins.remove(&id);
                                    } else {
                                        l.story.pins.insert(id, v);
                                    }
                                });
                            }
                        },
                        option {
                            value: "",
                            selected: !story.pins.contains_key(&o.id),
                            {t!("cw-story-pin-oldest")}
                        }
                        for h in holders {
                            option {
                                key: "{h.id}",
                                value: "{h.id}",
                                selected: story.pins.get(&o.id) == Some(&h.id),
                                {model::short(&h.title, 32)}
                            }
                        }
                    }
                }
            }
        }
    }
}
