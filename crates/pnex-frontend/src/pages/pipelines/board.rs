//! Cells of the pipeline list (pipelines.md §6.3): how the last runs ended,
//! the position read and the pauses of hosts.

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::pipelines::{
    BoardPosition, HostPause, PipelineBoardRow, PipelineOrigin, PipelineRunEnd, PositionKind,
};

use super::studio::run_end_label;
use crate::components::ontology::short_time;

/// Ticks a row always shows, empty slots first when it ran fewer times.
const TICKS: usize = 20;

fn tick_class(end: PipelineRunEnd) -> &'static str {
    match end {
        PipelineRunEnd::Done => "bg-green-600",
        PipelineRunEnd::Empty => "bg-green-300",
        PipelineRunEnd::Running => "bg-signal",
        PipelineRunEnd::Throttled => "bg-amber-300",
        PipelineRunEnd::Stopped => "bg-gray-400",
        PipelineRunEnd::Lost => "bg-amber-500",
        PipelineRunEnd::Failed => "bg-red-500",
    }
}

/// Where the pipeline comes from, under its name.
pub(super) fn origin_label(r: &PipelineBoardRow) -> String {
    match r.origin {
        PipelineOrigin::Org => t!("pipe-board-origin-org").to_string(),
        PipelineOrigin::Pack => {
            t!("pipe-board-origin-pack", pack : r.pack.clone().unwrap_or_default()).to_string()
        }
    }
}

/// How the last runs ended, oldest on the left, and the last one in words.
#[component]
pub(super) fn Ticks(row: PipelineBoardRow) -> Element {
    let failed = row
        .ticks
        .iter()
        .filter(|e| matches!(e, PipelineRunEnd::Failed | PipelineRunEnd::Lost))
        .count();
    let summary = t!(
        "pipe-board-ticks", runs : row.ticks.len(), failed : failed
    )
    .to_string();
    let blank = TICKS.saturating_sub(row.ticks.len());
    let last = match (&row.last_run_at, row.last_rows) {
        (Some(at), Some(rows)) => {
            t!("pipe-board-last", at : short_time(at), rows : rows).to_string()
        }
        (Some(at), None) => short_time(at),
        _ => t!("pipe-board-no-run").to_string(),
    };
    rsx! {
        div { class: "space-y-1",
            div {
                class: "flex h-4 items-end gap-px",
                role: "img",
                "aria-label": "{summary}",
                for i in 0..blank {
                    span {
                        key: "b{i}",
                        class: "h-1.5 w-1.5 shrink-0 rounded-sm bg-gray-200",
                    }
                }
                for (i, end) in row.ticks.iter().enumerate() {
                    span {
                        key: "t{i}",
                        class: "h-4 w-1.5 shrink-0 rounded-sm {tick_class(*end)}",
                        title: "{run_end_label(*end)}",
                    }
                }
            }
            p { class: "text-xs text-slate tabular-nums", "{last}" }
        }
    }
}

/// The first position of the pipeline in one line, or a dash.
#[component]
pub(super) fn PositionCell(position: Option<BoardPosition>) -> Element {
    let Some(p) = position else {
        return rsx! {
            span { class: "text-slate", "—" }
        };
    };
    let (line, done, total) = match p.kind {
        PositionKind::Items => {
            let (done, total) = (p.done.unwrap_or(0), p.total.unwrap_or(0));
            let line = match &p.complete_through {
                Some(period) => {
                    t!("pipe-progress-complete-through", period : period.clone()).to_string()
                }
                None => t!("pipe-board-items", done : done, total : total).to_string(),
            };
            (line, done, total)
        }
        PositionKind::Cursor => (
            t!("pipe-board-cursor", value : p.value.clone().unwrap_or_else(|| "—".into()))
                .to_string(),
            0,
            0,
        ),
        PositionKind::Inbox => (
            t!("pipe-board-inbox", unread : p.unread.unwrap_or(0)).to_string(),
            0,
            0,
        ),
    };
    rsx! {
        div { class: "min-w-0 space-y-1",
            p {
                class: "truncate text-sm text-ink tabular-nums",
                title: "{line}",
                "{line}"
            }
            if total > 0 {
                div { class: "h-1 w-full max-w-32 overflow-hidden rounded-full bg-gray-100",
                    div {
                        class: "h-full bg-green-600",
                        style: "width: {done as f64 * 100.0 / total as f64}%",
                    }
                }
            }
        }
    }
}

/// The hosts that pushed back, above the list: their pipelines start again alone.
#[component]
pub(super) fn PauseBanner(pauses: Vec<HostPause>) -> Element {
    rsx! {
        for p in pauses {
            div {
                key: "{p.host}",
                class: "mb-3 rounded-md border border-amber-200 bg-amber-50 px-3 py-2 text-sm text-amber-900",
                role: "status",
                p { class: "font-medium",
                    {t!("pipe-board-pause", host : p.host.clone(), until : short_time(& p.until))}
                }
                p { class: "text-xs", {t!("pipe-board-pause-help")} }
            }
        }
    }
}
