//! Progress of a pipeline (pipeline-observation.md §3.15, D1076–D1080): its state, what
//! it read of each source and when the rest is read, laid out as the page's
//! Observe mode (§6.3). Polled while it moves.

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::pipelines::{
    CoverageCell, CoverageStep, CursorPosition, Eta, InboxPosition, ItemCounts, ItemsPosition,
    PartitionProgress, PartitionState, PipelineProgress, PipelineState, Position,
};

use super::code_label;
use crate::api;
use crate::api::error_i18n::localize;
use crate::components::ontology::short_time;
use crate::components::ui::{BTN_SECONDARY_SM, FIELD_HELP, PANEL};

/// Seconds between two reads while the pipeline moves.
const POLL_SECS: u64 = 5;
/// Reads skipped while it stands still: it is read every 30 s.
const STILL_EVERY: u32 = 6;
/// Partitions read per click, the most `…/partitions` gives.
const PAGE: usize = 100;

pub(super) fn state_label(s: PipelineState) -> String {
    match s {
        PipelineState::Due => t!("pipe-state-due"),
        PipelineState::Running => t!("pipe-state-running"),
        PipelineState::Paused => t!("pipe-state-paused"),
        PipelineState::WaitingUpstream => t!("pipe-state-waiting-upstream"),
        PipelineState::CatchingUp => t!("pipe-state-catching-up"),
        PipelineState::UpToDate => t!("pipe-state-up-to-date"),
        PipelineState::Failed => t!("pipe-state-failed"),
    }
    .to_string()
}

fn moving(s: PipelineState) -> bool {
    matches!(
        s,
        PipelineState::Running | PipelineState::CatchingUp | PipelineState::Paused
    )
}

fn eta_label(e: &Eta) -> String {
    match (&e.at, e.reason.as_deref()) {
        (Some(at), _) => short_time(at),
        (None, Some("complete")) => t!("pipe-progress-eta-complete").to_string(),
        (None, Some("stalled")) => t!("pipe-progress-eta-stalled").to_string(),
        _ => t!("pipe-progress-eta-none").to_string(),
    }
}

/// The segments of a bar: (class, count, label), in reading order. An
/// empty item is settled, never a hole: it reads as done, lighter.
fn segments(c: &ItemCounts) -> [(&'static str, i64, String); 5] {
    [
        ("bg-green-600", c.done, t!("pipe-item-done").to_string()),
        ("bg-green-200", c.empty, t!("pipe-item-empty").to_string()),
        ("bg-red-500", c.failed, t!("pipe-item-failed").to_string()),
        (
            "bg-amber-400",
            c.waiting,
            t!("pipe-item-waiting").to_string(),
        ),
        (
            "bg-transparent",
            c.pending,
            t!("pipe-item-pending").to_string(),
        ),
    ]
}

#[component]
fn Bar(counts: ItemCounts, thin: bool) -> Element {
    let total = counts.done + counts.empty + counts.failed + counts.waiting + counts.pending;
    let summary = segments(&counts)
        .iter()
        .map(|(_, n, l)| format!("{l} {n}"))
        .collect::<Vec<_>>()
        .join(", ");
    let height = if thin { "h-1.5" } else { "h-2.5" };
    rsx! {
        div {
            class: "flex {height} w-full overflow-hidden rounded-full bg-gray-100",
            role: "img",
            "aria-label": "{summary}",
            if total > 0 {
                for (i, (class, n, _)) in segments(&counts).into_iter().enumerate() {
                    if n > 0 {
                        div {
                            key: "{i}",
                            class: "{class} h-full transition-[width] duration-200 ease-out motion-reduce:transition-none",
                            style: "width: {n as f64 * 100.0 / total as f64}%",
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn Legend(counts: ItemCounts) -> Element {
    rsx! {
        ul { class: "flex flex-wrap gap-x-3 gap-y-1 text-xs text-slate",
            for (i, (class, n, label)) in segments(&counts).into_iter().enumerate() {
                li { key: "{i}", class: "flex items-center gap-1",
                    span { class: "inline-block h-2 w-2 rounded-full border border-line {class}" }
                    "{label} {n}"
                }
            }
        }
    }
}

#[component]
fn PartitionRow(p: PartitionProgress) -> Element {
    let retired = p.state == PartitionState::Retired;
    let read = p.by_state.done + p.by_state.empty;
    let dim = if retired { "opacity-50" } else { "" };
    rsx! {
        li { class: "space-y-1 py-2 {dim}", "data-testid": "pipe-partition",
            div { class: "flex items-baseline justify-between gap-2 text-sm",
                span { class: "min-w-0 truncate font-medium", title: "{p.label}", "{p.label}" }
                span { class: "shrink-0 tabular-nums text-slate", "{read} / {p.total}" }
            }
            Bar { counts: p.by_state.clone(), thin: true }
            div { class: "flex flex-wrap justify-between gap-x-3 text-xs text-slate",
                if retired {
                    span { {t!("pipe-progress-retired")} }
                } else if let Some(c) = &p.complete_through {
                    span { {t!("pipe-progress-complete-through", period : c.clone())} }
                } else {
                    span {}
                }
                if !retired {
                    span { {t!("pipe-progress-eta-at", at : eta_label(& p.eta))} }
                }
            }
        }
    }
}

#[component]
fn ItemsView(pipeline_id: String, items: ItemsPosition) -> Element {
    // Partitions read past the first ones the progress carries.
    let mut more = use_signal(Vec::<PartitionProgress>::new);
    let mut error = use_signal(|| None::<String>);
    let read = items.by_state.done + items.by_state.empty;
    let shown = items.partitions.len() + more.read().len();
    let left = (items.partitions_count as usize).saturating_sub(shown);
    let next = left.min(PAGE);
    // One partition without a name is the whole enumeration: the bar above says it.
    let single =
        items.partitions_count == 1 && items.partitions.first().is_some_and(|p| p.label.is_empty());
    rsx! {
        section { class: "space-y-2", "data-testid": "pipe-position-items",
            div { class: "flex flex-wrap items-baseline justify-between gap-x-2",
                p { class: "text-sm font-medium",
                    {t!("pipe-progress-items", done : read, total : items.total)}
                }
                if let Some(c) = &items.complete_through {
                    p { class: "text-sm text-slate",
                        {t!("pipe-progress-complete-through", period : c.clone())}
                    }
                }
            }
            Bar { counts: items.by_state.clone(), thin: false }
            Legend { counts: items.by_state.clone() }
            if let Some(at) = &items.total_changed_at {
                p { class: FIELD_HELP, {t!("pipe-progress-total-changed", at : short_time(at))} }
            }
            if !single {
                p { class: "pt-1 text-xs text-slate",
                    {t!("pipe-progress-partitions", count : items.partitions_count)}
                }
                ul { class: "divide-y divide-line",
                    for p in items.partitions.iter().chain(more.read().iter()) {
                        PartitionRow { key: "{p.label}", p: p.clone() }
                    }
                }
                if left > 0 {
                    button {
                        class: BTN_SECONDARY_SM,
                        "data-testid": "pipe-partitions-more",
                        onclick: move |_| {
                            let id = pipeline_id.clone();
                            spawn(async move {
                                match api::pipelines::partitions(&id, shown).await {
                                    Ok(page) => more.with_mut(|m| m.extend(page.results)),
                                    Err(e) => error.set(Some(localize(&e))),
                                }
                            });
                        },
                        {t!("pipe-progress-more", count : next)}
                    }
                }
                if let Some(e) = error() {
                    p { class: "text-sm text-alarm", "{e}" }
                }
            }
        }
    }
}

#[component]
pub(super) fn Fact(label: String, value: String) -> Element {
    rsx! {
        div { class: "flex justify-between gap-3 text-sm",
            dt { class: "min-w-0 text-slate [overflow-wrap:anywhere]", "{label}" }
            dd {
                class: "min-w-0 truncate text-right tabular-nums",
                title: "{value}",
                "{value}"
            }
        }
    }
}

#[component]
fn CursorView(c: CursorPosition) -> Element {
    let never = t!("pipe-progress-never").to_string();
    let when = |t: &Option<String>| t.as_deref().map(short_time).unwrap_or(never.clone());
    rsx! {
        section { class: "space-y-1", "data-testid": "pipe-position-cursor",
            p { class: "text-sm font-medium [overflow-wrap:anywhere]",
                {
                    t!(
                        "pipe-progress-cursor", connector : c.connector.clone(), column : c.column
                        .clone()
                    )
                }
            }
            dl { class: "space-y-1",
                Fact {
                    label: t!("pipe-progress-cursor-value").to_string(),
                    value: c.value.clone().unwrap_or(never.clone()),
                }
                Fact {
                    label: t!("pipe-progress-cursor-advanced").to_string(),
                    value: when(&c.advanced_at),
                }
                if c.next_full_read_at.is_some() {
                    Fact {
                        label: t!("pipe-progress-cursor-full").to_string(),
                        value: when(&c.next_full_read_at),
                    }
                }
            }
            if c.capped {
                p { class: FIELD_HELP, {t!("pipe-progress-cursor-capped")} }
            }
        }
    }
}

#[component]
fn InboxView(i: InboxPosition) -> Element {
    let never = t!("pipe-progress-never").to_string();
    let when = |t: &Option<String>| t.as_deref().map(short_time).unwrap_or(never.clone());
    rsx! {
        section { class: "space-y-1", "data-testid": "pipe-position-inbox",
            p { class: "text-sm font-medium [overflow-wrap:anywhere]",
                {t!("pipe-progress-inbox", connector : i.connector.clone())}
            }
            dl { class: "space-y-1",
                Fact {
                    label: t!("pipe-progress-inbox-unread").to_string(),
                    value: i.unread.to_string(),
                }
                if i.unread > 0 {
                    Fact {
                        label: t!("pipe-progress-inbox-oldest").to_string(),
                        value: when(&i.oldest_unread_at),
                    }
                }
                Fact {
                    label: t!("pipe-progress-inbox-last").to_string(),
                    value: when(&i.last_received_at),
                }
            }
        }
    }
}

/// The Observe mode of a pipeline (§6.3): where it stands, its coverage, its
/// runs with how long each step took, then its schedule, errors and Tables.
#[component]
fn ProgressView(
    pipeline_id: String,
    schedule: String,
    p: PipelineProgress,
    runs: Element,
    extra: Option<Element>,
) -> Element {
    let has_items = p.positions.iter().any(|x| matches!(x, Position::Items(_)));
    let failed: i64 = p
        .positions
        .iter()
        .map(|x| match x {
            Position::Items(i) => i.by_state.failed,
            _ => 0,
        })
        .sum();
    // A connector reads in order: its pipeline runs once at a time (D1086).
    let ordered = p
        .positions
        .iter()
        .any(|x| matches!(x, Position::Cursor(_) | Position::Inbox(_)));
    // Under ten an hour, the decimal keeps a slow pipeline from reading 0.
    let per_hour = p.throughput.h24.items;
    let rate = if per_hour < 10.0 {
        format!("{per_hour:.1}")
    } else {
        format!("{per_hour:.0}")
    };
    let rate = t!("pipe-progress-rate-value", items : rate).to_string();
    let never = t!("pipe-progress-never").to_string();
    let current = p.current_item.as_ref().map(|c| {
        [Some(c.label.clone()), c.period.clone()]
            .into_iter()
            .flatten()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    });
    let size = |n: u64| crate::pages::system::format_bytes(n as f64);
    let work = p.work.as_ref().map(|w| {
        let collected = match w.expected_bytes {
            Some(all) => {
                t!("pipe-progress-collected-of", done : size(w.collected_bytes), total : size(all))
            }
            None => t!("pipe-progress-collected", done : size(w.collected_bytes)),
        };
        let slices = (w.slices > 0).then(|| {
            t!("pipe-progress-slices", done : w.slices_done, total : w.slices).to_string()
        });
        [Some(collected.to_string()), slices]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" · ")
    });
    rsx! {
        div { class: "space-y-5",
            section { class: "{PANEL} space-y-4 p-5",
                div { class: "flex flex-wrap items-center gap-x-3 gap-y-1",
                    if let Some(r) = &p.reason {
                        p { class: "min-w-0 text-sm text-slate [overflow-wrap:anywhere]",
                            {code_label(&r.code, Some(&r.args))}
                        }
                    }
                    if let Some(item) = current {
                        p {
                            class: "min-w-0 truncate text-sm",
                            title: "{item}",
                            {t!("pipe-progress-current", item : item.clone())}
                        }
                    }
                    if let Some(work) = work {
                        p { class: "text-sm tabular-nums text-slate", "{work}" }
                    }
                }
                if p.positions.is_empty() {
                    p { class: FIELD_HELP, {t!("pipe-progress-no-position")} }
                }
                for (i, pos) in p.positions.iter().enumerate() {
                    div { key: "{i}", class: "max-w-4xl",
                        match pos {
                            Position::Items(items) => rsx! {
                                ItemsView { pipeline_id: pipeline_id.clone(), items: items.clone() }
                            },
                            Position::Cursor(c) => rsx! {
                                CursorView { c: c.clone() }
                            },
                            Position::Inbox(b) => rsx! {
                                InboxView { i: b.clone() }
                            },
                        }
                    }
                }
                dl { class: "flex flex-wrap gap-x-8 gap-y-1",
                    if let Some(at) = &p.next_run_at {
                        Fact {
                            label: t!("pipe-progress-next-run").to_string(),
                            value: short_time(at),
                        }
                    }
                    if has_items {
                        Fact {
                            label: t!("pipe-progress-eta").to_string(),
                            value: eta_label(&p.eta),
                        }
                        Fact {
                            label: t!("pipe-progress-rate").to_string(),
                            value: rate.clone(),
                        }
                    }
                }
            }
            for (i, pos) in p.positions.iter().enumerate() {
                if let Position::Items(items) = pos {
                    section { key: "{i}", class: "{PANEL} p-5",
                        CoverageCard {
                            pipeline_id: pipeline_id.clone(),
                            moved: items.by_state.done + items.by_state.empty + items.by_state.failed,
                        }
                    }
                }
            }
            div { class: "flex flex-wrap items-start gap-5",
                section { class: "{PANEL} min-w-0 flex-[2_1_34rem] p-5",
                    p { class: "mb-2 text-base font-semibold", {t!("pipe-tab-runs")} }
                    {runs}
                }
                aside { class: "flex min-w-0 flex-[1_1_18rem] flex-col gap-5",
                    section { class: "{PANEL} space-y-2 p-5",
                        p { class: "text-base font-semibold", {t!("pipe-progress-concurrency")} }
                        dl { class: "space-y-1",
                            Fact {
                                label: t!("pipe-progress-schedule").to_string(),
                                value: schedule.clone(),
                            }
                            Fact {
                                label: t!("pipe-progress-concurrency-runs").to_string(),
                                value: p.concurrency.runs.to_string(),
                            }
                            if has_items {
                                Fact {
                                    label: t!("pipe-progress-concurrency-items").to_string(),
                                    value: p.concurrency.items.to_string(),
                                }
                            }
                        }
                        if p.state == PipelineState::CatchingUp {
                            p { class: FIELD_HELP, {t!("pipe-progress-schedule-catching-up")} }
                        }
                        if ordered {
                            p { class: FIELD_HELP, {t!("pipe-progress-concurrency-ordered")} }
                        }
                    }
                    {extra}
                    if failed > 0 && crate::state::access::can("pipelines:read") {
                        section { class: "{PANEL} p-5",
                            ErrorsCard { pipeline_id: pipeline_id.clone(), failed }
                        }
                    }
                    if !p.tables.is_empty() {
                        section { class: "{PANEL} space-y-2 p-5",
                            p { class: "text-base font-semibold", {t!("pipe-progress-tables")} }
                            dl { class: "space-y-1",
                                for tc in p.tables.iter() {
                                    Fact {
                                        key: "{tc.table}",
                                        label: tc.table.clone(),
                                        value: tc.committed_at.as_deref().map(short_time).unwrap_or(never.clone()),
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

fn cell_tone(c: &CoverageCell) -> (&'static str, String) {
    let taken = c.done + c.empty;
    if c.failed > 0 {
        ("bg-red-500", t!("pipe-item-failed").to_string())
    } else if c.waiting > 0 {
        ("bg-amber-400", t!("pipe-item-waiting").to_string())
    } else if c.pending > 0 && taken > 0 {
        ("bg-green-600/40", t!("pipe-coverage-partial").to_string())
    } else if c.pending > 0 {
        (
            "bg-white ring-1 ring-inset ring-line",
            t!("pipe-item-pending").to_string(),
        )
    } else if c.done > 0 {
        ("bg-green-600", t!("pipe-item-done").to_string())
    } else {
        ("bg-green-200", t!("pipe-item-empty").to_string())
    }
}

/// The steps a grid at `axis` can be read at: its own and wider (D1081).
fn steps_from(axis: CoverageStep) -> Vec<CoverageStep> {
    use CoverageStep as S;
    let wider: &[S] = match axis {
        S::Hour | S::Day => &[S::Day, S::Week, S::Month, S::Year],
        S::Week => &[S::Year],
        S::Month => &[S::Quarter, S::Year],
        S::Quarter => &[S::Year],
        S::Year => &[],
    };
    std::iter::once(axis)
        .chain(wider.iter().copied().filter(|s| *s != axis))
        .collect()
}

fn step_label(s: CoverageStep) -> String {
    match s {
        CoverageStep::Hour => t!("pipe-coverage-hour"),
        CoverageStep::Day => t!("pipe-coverage-day"),
        CoverageStep::Week => t!("pipe-coverage-week"),
        CoverageStep::Month => t!("pipe-coverage-month"),
        CoverageStep::Quarter => t!("pipe-coverage-quarter"),
        CoverageStep::Year => t!("pipe-coverage-year"),
    }
    .to_string()
}

/// Items by period and partition, one square per period (D1081). Read again
/// when items move; hidden without a periods axis.
#[component]
fn CoverageCard(pipeline_id: String, moved: i64) -> Element {
    let id = use_signal(|| pipeline_id.clone());
    let mut step = use_signal(|| None::<CoverageStep>);
    let mut axis = use_signal(|| None::<CoverageStep>);
    let grid = use_resource(use_reactive!(|moved| async move {
        let _ = moved;
        api::pipelines::coverage(&id(), step()).await
    }));
    let read = grid.read().clone();
    let Some(Ok(c)) = read else {
        return rsx! {};
    };
    let Some(shown) = c.step else {
        return rsx! {};
    };
    // The first read is at the axis step: it bounds the choices.
    if axis().is_none() {
        axis.set(Some(shown));
    }
    let choices = steps_from(axis().unwrap_or(shown));
    let legend = [
        ("bg-green-600", t!("pipe-item-done").to_string()),
        ("bg-green-200", t!("pipe-item-empty").to_string()),
        ("bg-green-600/40", t!("pipe-coverage-partial").to_string()),
        ("bg-red-500", t!("pipe-item-failed").to_string()),
        ("bg-amber-400", t!("pipe-item-waiting").to_string()),
        (
            "bg-white ring-1 ring-inset ring-line",
            t!("pipe-item-pending").to_string(),
        ),
    ];
    rsx! {
        section { class: "space-y-2", "data-testid": "pipe-coverage",
            div { class: "flex flex-wrap items-center gap-2",
                p { class: "text-base font-semibold", {t!("pipe-coverage")} }
                if choices.len() > 1 {
                    div {
                        class: "ml-auto flex overflow-hidden rounded-md border border-line text-xs",
                        role: "group",
                        "aria-label": t!("pipe-coverage-step").to_string(),
                        for s in choices {
                            button {
                                key: "{step_label(s)}",
                                r#type: "button",
                                class:
                                if s == shown {
                                    "bg-signal-soft px-2 py-1 text-signal"
                                } else {
                                    "px-2 py-1 text-slate hover:text-ink"
                                },
                                "aria-pressed": "{s == shown}",
                                onclick: move |_| async move {
                                    step.set(Some(s));
                                    grid.clone().restart();
                                },
                                {step_label(s)}
                            }
                        }
                    }
                }
            }
            if c.periods.is_empty() {
                p { class: FIELD_HELP, {t!("pipe-coverage-empty")} }
            }
            div { class: "space-y-1.5",
                for row in c.rows.iter() {
                    div { key: "{row.partition}", class: "space-y-0.5",
                        if c.partitions > 1 {
                            p {
                                class: "truncate text-xs text-slate",
                                title: "{row.partition}",
                                "{row.partition}"
                            }
                        }
                        div { class: "flex flex-wrap gap-[2px]",
                            for period in c.periods.iter() {
                                match row.cells.iter().find(|x| &x.period == period) {
                                    Some(cell) => {
                                        let (class, state) = cell_tone(cell);
                                        let rows = t!("pipe-rows", n : cell.rows).to_string();
                                        rsx! {
                                            span {
                                                key: "{period}",
                                                class: "h-2.5 w-2.5 shrink-0 rounded-[2px] {class}",
                                                title: "{period} · {state} · {rows}",
                                            }
                                        }
                                    }
                                    // The source has no item for this period.
                                    None => rsx! {
                                        span { key: "{period}", class: "h-2.5 w-2.5 shrink-0" }
                                    },
                                }
                            }
                        }
                    }
                }
            }
            if c.partitions > c.rows.len() as i64 {
                p { class: FIELD_HELP,
                    {t!("pipe-coverage-more", shown : c.rows.len(), count : c.partitions)}
                }
            }
            ul { class: "flex flex-wrap gap-x-3 gap-y-1 text-xs text-slate",
                for (i, (class, label)) in legend.into_iter().enumerate() {
                    li { key: "{i}", class: "flex items-center gap-1",
                        span { class: "inline-block h-2.5 w-2.5 rounded-[2px] {class}" }
                        "{label}"
                    }
                }
            }
        }
    }
}

/// The failed items by code, and taking them again (D1083). Read again
/// when the count of failed items moves.
#[component]
fn ErrorsCard(pipeline_id: String, failed: i64) -> Element {
    let id = use_signal(|| pipeline_id.clone());
    let mut done = use_signal(|| None::<Result<i64, String>>);
    let mut busy = use_signal(|| false);
    let errors = use_resource(use_reactive!(|failed| async move {
        let _ = failed;
        api::pipelines::errors(&id()).await
    }));
    let read = errors.read().clone();
    let Some(Ok(e)) = read else {
        return rsx! {};
    };
    // The soonest a run takes one again by itself.
    let next = e
        .groups
        .iter()
        .flat_map(|g| g.items.iter())
        .filter_map(|i| i.retry_at.clone())
        .min();
    rsx! {
        section { class: "space-y-2",
            p { class: "text-base font-semibold", {t!("pipe-errors")} }
            p { class: "text-sm",
                span { class: "font-medium", {t!("pipe-errors-failed", count : e.failed)} }
                " "
                match next {
                    Some(at) => rsx! {
                        {t!("pipe-errors-retry-at", at : short_time(& at))}
                    },
                    None => rsx! {
                        {t!("pipe-errors-retry-never")}
                    },
                }
            }
            ul { class: "list-disc space-y-0.5 pl-5 text-sm text-slate",
                for g in e.groups.iter() {
                    li { key: "{g.code}", class: "[overflow-wrap:anywhere]",
                        {t!("pipe-errors-group", code : code_label(& g.code, None), count : g.count)}
                    }
                }
            }
            if crate::state::access::can("pipelines:run") {
                button {
                    class: BTN_SECONDARY_SM,
                    disabled: busy(),
                    onclick: move |_| async move {
                        busy.set(true);
                        let out = api::pipelines::retry(&id()).await;
                        busy.set(false);
                        done.set(Some(out.map(|r| r.items).map_err(|e| localize(&e))));
                    },
                    {t!("pipe-errors-retry")}
                }
            }
            match done() {
                Some(Ok(n)) => rsx! {
                    p { class: FIELD_HELP, {t!("pipe-errors-retried", count : n)} }
                },
                Some(Err(m)) => rsx! {
                    p { class: "text-sm text-alarm", {m} }
                },
                None => rsx! {},
            }
        }
    }
}

/// The Observe mode of a pipeline, read again every few seconds while it
/// runs, catches up or waits for a host, every 30 s otherwise. Without the
/// right to read Tables, only the run journal shows. `extra`: cards of the
/// side column the page adds (a pack pipeline's concurrency).
#[component]
pub(super) fn Observer(pipeline_id: String, schedule: String, extra: Option<Element>) -> Element {
    let id = use_signal(|| pipeline_id.clone());
    let mut tick = use_signal(|| 0u32);
    let can_observe = crate::state::access::can("datasets:read");
    let progress = use_resource(move || async move {
        let _ = tick();
        match can_observe {
            true => Some(api::pipelines::progress(&id()).await),
            false => None,
        }
    });
    let runs = use_resource(move || async move {
        let _ = tick();
        api::pipelines::runs(&id(), 20).await
    });
    use_future(move || async move {
        let mut beats = 0u32;
        loop {
            crate::util::sleep(std::time::Duration::from_secs(POLL_SECS)).await;
            beats += 1;
            // A due pipeline starts by itself: read it again, only less often.
            let fast = matches!(&*progress.peek(), Some(Some(Ok(p))) if moving(p.state));
            if fast || beats.is_multiple_of(STILL_EVERY) {
                tick.with_mut(|n| *n += 1);
            }
        }
    });
    let journal = match &*runs.read() {
        Some(Ok(page)) => rsx! {
            super::studio::RunList { pipeline_id: id(), runs: page.results.clone() }
        },
        Some(Err(e)) => rsx! {
            p { class: "text-sm text-alarm", {localize(e)} }
        },
        None => rsx! {},
    };
    let read = progress.read().clone();
    match read {
        None => rsx! {
            p { class: FIELD_HELP, {t!("pipe-progress-loading")} }
        },
        Some(None) => rsx! {
            section { class: "{PANEL} p-5", {journal} }
        },
        Some(Some(Err(e))) => rsx! {
            p { class: "text-sm text-alarm", {localize(&e)} }
        },
        Some(Some(Ok(p))) => rsx! {
            ProgressView {
                pipeline_id: id(),
                schedule: schedule.clone(),
                p,
                runs: journal,
                extra,
            }
        },
    }
}
