//! Page of a table: its first rows, its versions with their checks, its lineage, how
//! fresh it must stay, and a CSV to load.

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::datasets::{
    Dataset, DatasetTransaction, DatasetTransactionKind, DatasetTransactionState,
    FRESHNESS_HOURS_MAX,
};
use pnex_core::ontology::api::ObjectRef;
use pnex_core::pipelines::DatasetLineage;
use pnex_core::resources::KIND_DATASET;

use super::graph::{GraphNode, TableGraph};
use super::{code_label, tone, BADGE};
use crate::api;
use crate::api::error_i18n::localize;
use crate::app::Route;
use crate::components::confirm::ConfirmDialog;
use crate::components::crud::layout::ListLayout;
use crate::components::markings::MarkingsPanel;
use crate::components::ontology::{link_label, short_time};
use crate::components::ui::{
    BTN_DANGER, BTN_SECONDARY_SM, FIELD_ERROR, FIELD_HELP, FIELD_LABEL, INPUT, PANEL,
};
use crate::state::access::can;
use crate::state::toasts;

/// First rows of a table, with the type of each column.
#[component]
pub(super) fn SamplePanel(
    dataset_id: String,
    columns: Vec<pnex_core::datasets::DatasetColumn>,
    #[props(default)] as_of: Option<String>,
    /// Changes when the table may have a new version.
    #[props(default)]
    generation: u32,
) -> Element {
    let profile_id = dataset_id.clone();
    let reading_past = as_of.is_some();
    let sample = use_resource(use_reactive!(|dataset_id, as_of, generation| async move {
        let _ = generation;
        api::pipelines::sample(&dataset_id, as_of.as_deref()).await
    }));
    // The footers describe the current view only.
    let profile = use_resource(use_reactive!(
        |profile_id, reading_past, generation| async move {
            let _ = generation;
            if reading_past {
                return None;
            }
            api::pipelines::profile(&profile_id).await.ok()
        }
    ));
    let filled = move |name: &str| {
        let p = profile.read();
        let pct = p.as_ref()?.as_ref()?.filled_pct(name)?;
        Some(t!("pipe-column-filled", pct: pct).to_string())
    };
    let type_of = move |name: &str| {
        columns
            .iter()
            .find(|c| c.name == name)
            .map(|c| c.data_type.clone())
            .unwrap_or_default()
    };
    let shown = match &*sample.read() {
        None => rsx! {},
        Some(Err(e)) => rsx! {
            p { class: "p-3 text-sm text-alarm", "{localize(e)}" }
        },
        Some(Ok(s)) if s.columns.is_empty() => rsx! {
            p { class: "p-3 text-sm text-slate", {t!("pipe-table-no-rows")} }
        },
        Some(Ok(s)) => rsx! {
            div { class: "overflow-x-auto", "data-testid": "table-sample",
                table { class: "min-w-full text-xs",
                    thead {
                        tr {
                            for c in s.columns.iter() {
                                th {
                                    key: "{c}",
                                    class: "border-b border-line px-2 py-1.5 text-left font-medium text-ink",
                                    div { "{c}" }
                                    div { class: "font-normal text-slate", "{type_of(c)}" }
                                    if let Some(text) = filled(c) {
                                        div { class: "font-normal text-slate", "{text}" }
                                    }
                                }
                            }
                        }
                    }
                    tbody {
                        for (i, row) in s.rows.iter().enumerate() {
                            tr { key: "{i}",
                                for (j, v) in row.iter().enumerate() {
                                    td {
                                        key: "{j}",
                                        class: "max-w-xs truncate border-b border-line px-2 py-1 text-ink",
                                        {v.clone().unwrap_or_default()}
                                    }
                                }
                            }
                        }
                    }
                }
            }
        },
    };
    shown
}

/// What the Table means and who answers for it (catalog.md D1190): the sheet of its
/// ontology object, read here and written there.
#[component]
fn CatalogPanel(dataset_id: String) -> Element {
    let sheet = use_resource(use_reactive!(|dataset_id| async move {
        let object = api::ontology::resolve(KIND_DATASET, &dataset_id).await?;
        let links = api::ontology::object_links(&object.id, None, None, false).await?;
        Ok::<_, api::error::ApiError>((object, links))
    }));
    let link_types = use_resource(|| async { api::ontology::link_types().await });
    let (object, links) = match &*sheet.read() {
        Some(Ok(s)) => s.clone(),
        Some(Err(e)) => {
            let text = localize(e);
            return rsx! {
                p { class: FIELD_ERROR, "{text}" }
            };
        }
        None => return rsx! {},
    };
    let description = object
        .properties
        .get("description")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();
    // One line per kind of link, its targets in order: "steward: Ada, Finance data".
    let mut rows: Vec<(String, Vec<ObjectRef>)> = Vec::new();
    if let Some(Ok(types)) = &*link_types.read() {
        for l in links.iter().filter(|l| l.source.id == object.id) {
            let def = types.iter().find(|t| t.def.key == l.link_type);
            let label = link_label(def.map(|t| &t.def), &l.link_type, false);
            match rows.iter_mut().find(|(k, _)| *k == label) {
                Some((_, targets)) => targets.push(l.target.clone()),
                None => rows.push((label, vec![l.target.clone()])),
            }
        }
    }
    let empty = description.is_empty() && rows.is_empty();
    rsx! {
        section { class: "{PANEL} space-y-3 p-3", "data-testid": "table-catalog",
            div { class: "flex items-center justify-between gap-2",
                h2 { class: "text-sm font-semibold text-ink", {t!("pipe-table-catalog")} }
                Link {
                    class: BTN_SECONDARY_SM,
                    to: Route::OntologyObject {
                        id: object.id.clone(),
                    },
                    {t!("pipe-table-catalog-open")}
                }
            }
            if empty {
                p { class: FIELD_HELP, {t!("pipe-table-catalog-empty")} }
            }
            if !description.is_empty() {
                p { class: "whitespace-pre-line break-words text-sm text-ink", "{description}" }
            }
            if !rows.is_empty() {
                dl { class: "space-y-1 text-sm",
                    for (label, targets) in rows {
                        div { key: "{label}", class: "flex flex-wrap gap-x-2",
                            dt { class: "text-slate", "{label}" }
                            for target in targets {
                                dd {
                                    key: "{target.id}",
                                    class: "min-w-0 break-words",
                                    Link {
                                        class: "font-medium text-signal-600 hover:underline",
                                        to: Route::OntologyObject {
                                            id: target.id.clone(),
                                        },
                                        "{target.title}"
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

fn lineage_graph(table: &Dataset, l: &DatasetLineage) -> (Vec<GraphNode>, Vec<(String, String)>) {
    let node = |id: &str, detail: String| GraphNode {
        id: id.to_string(),
        detail,
        warn: false,
        icon: super::graph::TABLE_ICON,
    };
    let mut nodes = vec![GraphNode {
        warn: l.stale,
        ..node(
            &table.name,
            if l.stale {
                t!("pipe-table-behind").to_string()
            } else {
                t!("pipe-rows", n : table.rows).to_string()
            },
        )
    }];
    let mut edges = Vec::new();
    for u in &l.upstream {
        if !nodes.iter().any(|n| n.id == u.dataset_name) {
            nodes.push(node(&u.dataset_name, u.pipeline_name.clone()));
        }
        edges.push((u.dataset_name.clone(), table.name.clone()));
    }
    for d in &l.downstream {
        if !nodes.iter().any(|n| n.id == d.dataset_name) {
            nodes.push(node(&d.dataset_name, d.pipeline_name.clone()));
        }
        edges.push((table.name.clone(), d.dataset_name.clone()));
    }
    (nodes, edges)
}

/// Keyed by the Table, as `CaseWorkspace`: one picked in the lineage mounts a fresh page.
#[component]
pub fn PipelineTable(id: String) -> Element {
    rsx! {
        for id in std::iter::once(id) {
            TablePage { key: "{id}", id: id.clone() }
        }
    }
}

#[component]
fn TablePage(id: String) -> Element {
    let id = use_signal(|| id);
    let mut reload = use_signal(|| 0u32);
    let mut as_of = use_signal(|| None::<String>);
    let mut confirm_delete = use_signal(|| false);
    let mut message = use_signal(|| None::<String>);
    let mut delimiter = use_signal(|| ",".to_string());
    let mut uploading = use_signal(|| false);
    let mut progress = use_signal(|| None::<u8>);
    let mut hours = use_signal(String::new);
    let navigator = use_navigator();
    let table = use_resource(move || async move {
        let _ = reload();
        api::pipelines::table(&id()).await
    });
    let versions = use_resource(move || async move {
        let _ = reload();
        api::pipelines::versions_of_table(&id(), 20).await
    });
    let lineage = use_resource(move || async move {
        let _ = reload();
        api::pipelines::lineage(&id()).await
    });
    // The stored value fills the field once, then belongs to the person typing.
    use_effect(move || {
        if let Some(Ok(t)) = &*table.read() {
            if hours.peek().is_empty() {
                hours.set(t.max_age_hours.map(|h| h.to_string()).unwrap_or_default());
            }
        }
    });
    let current = match &*table.read() {
        Some(Ok(t)) => t.clone(),
        Some(Err(e)) => {
            let text = localize(e);
            return rsx! {
                p { class: "p-6 text-sm text-alarm", "{text}" }
            };
        }
        None => return rsx! {},
    };
    let can_write = can("datasets:write");
    let tables = use_resource(|| api::pipelines::tables(""));
    let open_by_name = move |name: String| {
        let found = match &*tables.read() {
            Some(Ok(list)) => list.iter().find(|t| t.name == name).map(|t| t.id.clone()),
            _ => None,
        };
        if let Some(id) = found {
            navigator.push(Route::PipelineTable { id });
        }
    };
    let save_freshness = move |_| {
        let text = hours().trim().to_string();
        let value = if text.is_empty() {
            None
        } else {
            match text.parse::<i32>() {
                Ok(h) if (1..=FRESHNESS_HOURS_MAX).contains(&h) => Some(h),
                _ => {
                    message.set(Some(t!("err-invalid").to_string()));
                    return;
                }
            }
        };
        message.set(None);
        spawn(async move {
            match api::pipelines::set_freshness(&id(), value).await {
                Ok(_) => {
                    toasts::success(t!("pipe-saved").to_string());
                    reload.with_mut(|r| *r += 1);
                }
                Err(e) => message.set(Some(localize(&e))),
            }
        });
    };
    let linked = match &*lineage.read() {
        Some(Ok(l)) if !l.upstream.is_empty() || !l.downstream.is_empty() => Some(l.clone()),
        _ => None,
    };
    let version_list = match &*versions.read() {
        Some(Ok(page)) => rsx! {
            ul { class: "divide-y divide-line",
                for v in page.results.clone() {
                    VersionLine {
                        key: "{v.id}",
                        version: v,
                        on_read: move |at: String| as_of.set(Some(at)),
                    }
                }
            }
        },
        Some(Err(e)) => rsx! {
            p { class: "p-3 text-sm text-alarm", "{localize(e)}" }
        },
        None => rsx! {},
    };
    let upload = move |evt: FormEvent| async move {
        if let Some(f) = evt.files().first().cloned() {
            uploading.set(true);
            message.set(None);
            let size = f.size().max(1);
            progress.set(Some(0));
            let on_sent = move |sent: u64| progress.set(Some((sent * 100 / size).min(100) as u8));
            // dioxus-web's `byte_stream` panics in the browser (e2e 2026-11-06), and it
            // read the whole file at once anyway.
            // shortcut: the file is held in memory, read it by slices of the Blob if a client sends several GB.
            let file = futures::stream::once(Box::pin(f.read_bytes()));
            let done = api::pipelines::upload_csv(&id(), &delimiter(), file, on_sent)
                .await
                .map_err(|e| localize(&e))
                .and_then(|u| match u.code {
                    Some(code) => Err(code_label(&code, u.args.as_ref())),
                    None => Ok(()),
                });
            progress.set(None);
            uploading.set(false);
            match done {
                Ok(_) => {
                    as_of.set(None);
                    reload.with_mut(|r| *r += 1);
                }
                Err(text) => message.set(Some(text)),
            }
        }
    };
    let summary = t!(
        "pipe-table-summary",
        rows: current.rows,
        size: crate::pages::system::format_bytes(current.bytes as f64)
    )
    .to_string();
    let sample_title = match as_of() {
        Some(at) => t!("pipe-table-sample-at", at: short_time(&at)).to_string(),
        None => t!("pipe-table-sample").to_string(),
    };
    rsx! {
        ListLayout {
            title: current.name.clone(),
            subtitle: Some(summary),
            on_back: move |_| {
                navigator.push(Route::Pipelines {});
            },
            on_refresh: move |_| reload.with_mut(|r| *r += 1),
            can_write: false,
            div { class: "space-y-4",
                if current.stale {
                    p { class: "text-sm text-alarm", {t!("pipe-table-stale-help")} }
                }
                if let Some(m) = message() {
                    p { class: FIELD_ERROR, "{m}" }
                }
                if can("ontology:read") {
                    CatalogPanel { dataset_id: id() }
                }
                section { class: PANEL,
                    h2 { class: "border-b border-line px-3 py-2 text-sm font-semibold text-ink",
                        "{sample_title}"
                    }
                    SamplePanel {
                        dataset_id: id(),
                        columns: current.columns.clone(),
                        as_of: as_of(),
                        generation: reload(),
                    }
                }
                if let Some(l) = linked {
                    LineagePanel {
                        table: current.clone(),
                        lineage: l,
                        on_select: open_by_name,
                    }
                }
                section { class: "{PANEL} p-3",
                    MarkingsPanel {
                        markings: current.markings.clone(),
                        on_add: move |key: String| {
                            spawn(async move {
                                match api::governance::mark_dataset(&id(), vec![key]).await {
                                    Ok(_) => reload.with_mut(|r| *r += 1),
                                    Err(e) => toasts::error(localize(&e)),
                                }
                            });
                        },
                        on_declassify: move |(marking, justification): (String, String)| {
                            spawn(async move {
                                let body = pnex_core::governance::Declassify {
                                    marking,
                                    justification,
                                };
                                match api::governance::declassify_dataset(&id(), &body).await {
                                    Ok(_) => reload.with_mut(|r| *r += 1),
                                    Err(e) => toasts::error(localize(&e)),
                                }
                            });
                        },
                    }
                }
                section { class: PANEL,
                    h2 { class: "border-b border-line px-3 py-2 text-sm font-semibold text-ink",
                        {t!("pipe-table-versions")}
                    }
                    if let Some(at) = &current.readable_since {
                        p { class: "{FIELD_HELP} px-3 pt-2",
                            {t!("pipe-table-readable-since", at : short_time(at))}
                        }
                    }
                    {version_list}
                    if as_of().is_some() {
                        div { class: "p-3",
                            button {
                                class: BTN_SECONDARY_SM,
                                onclick: move |_| as_of.set(None),
                                {t!("pipe-table-back-current")}
                            }
                        }
                    }
                }
                if can_write {
                    section { class: "{PANEL} space-y-3 p-3",
                        h2 { class: "text-sm font-semibold text-ink", {t!("pipe-table-load")} }
                        p { class: FIELD_HELP, {t!("pipe-table-load-help")} }
                        div {
                            label { class: FIELD_LABEL, r#for: "table-delimiter",
                                {t!("pipe-table-delimiter")}
                            }
                            select {
                                id: "table-delimiter",
                                class: INPUT,
                                value: "{delimiter}",
                                onchange: move |e| delimiter.set(e.value()),
                                option { value: ",", "," }
                                option { value: ";", ";" }
                                option { value: "\t", {t!("pipe-table-delimiter-tab")} }
                                option { value: "|", "|" }
                            }
                        }
                        input {
                            class: INPUT,
                            r#type: "file",
                            accept: ".csv,.tsv,.txt",
                            disabled: uploading(),
                            aria_label: t!("pipe-table-load"),
                            "data-testid": "table-upload",
                            onchange: upload,
                        }
                        if let Some(percent) = progress() {
                            p {
                                class: FIELD_HELP,
                                role: "status",
                                "data-testid": "table-upload-progress",
                                if percent < 100 {
                                    {t!("pipe-table-sending", percent : percent)}
                                } else {
                                    {t!("pipe-table-converting")}
                                }
                            }
                        }
                    }
                }
                CompactionPanel {
                    table: current.clone(),
                    on_change: move |_| reload.with_mut(|r| *r += 1),
                }
                if can_write {
                    section { class: "{PANEL} space-y-3 p-3",
                        h2 { class: "text-sm font-semibold text-ink", {t!("pipe-table-freshness")} }
                        p { class: FIELD_HELP, {t!("pipe-table-freshness-help")} }
                        div { class: "flex items-center gap-2",
                            input {
                                class: INPUT,
                                inputmode: "numeric",
                                aria_label: t!("pipe-table-freshness"),
                                value: "{hours}",
                                oninput: move |e| hours.set(e.value()),
                            }
                            button {
                                class: BTN_SECONDARY_SM,
                                onclick: save_freshness,
                                {t!("pipe-save")}
                            }
                        }
                    }
                }
                if can("datasets:delete") {
                    div {
                        button {
                            class: BTN_DANGER,
                            onclick: move |_| confirm_delete.set(true),
                            {t!("pipe-table-delete")}
                        }
                    }
                }
            }
        }
        if confirm_delete() {
            ConfirmDialog {
                title: t!("pipe-table-delete").to_string(),
                message: t!("pipe-table-delete-message", name : current.name.clone()).to_string(),
                confirm_label: t!("pipe-delete").to_string(),
                on_cancel: move |_| confirm_delete.set(false),
                on_confirm: move |_| {
                    confirm_delete.set(false);
                    spawn(async move {
                        match api::pipelines::delete_table(&id()).await {
                            Ok(()) => {
                                navigator.push(Route::Pipelines {});
                            }
                            Err(e) => message.set(Some(localize(&e))),
                        }
                    });
                },
            }
        }
    }
}

fn check_line(c: &pnex_core::pipelines::CheckResult) -> String {
    t!(
        "pipe-check-line",
        check: c.check.clone(),
        column: c.column.clone().unwrap_or_default(),
        value: c.value.clone(),
        limit: c.limit.clone()
    )
    .to_string()
}

#[component]
fn LineagePanel(
    table: Dataset,
    lineage: DatasetLineage,
    on_select: EventHandler<String>,
) -> Element {
    let (nodes, edges) = lineage_graph(&table, &lineage);
    rsx! {
        section { class: PANEL,
            h2 { class: "border-b border-line px-3 py-2 text-sm font-semibold text-ink",
                {t!("pipe-table-lineage")}
            }
            div { class: "overflow-x-auto",
                TableGraph {
                    nodes,
                    edges,
                    selected: Some(table.name.clone()),
                    on_select,
                }
            }
        }
    }
}

/// Files of the view, their sort key and « Compact now » (D1116–D1117, D1125).
#[component]
fn CompactionPanel(table: Dataset, on_change: EventHandler<()>) -> Element {
    let id = table.id.clone();
    let stored = table.compact_sort.join(", ");
    let mut sort = use_signal(|| stored.clone());
    let mut error = use_signal(|| None::<String>);
    let mut busy = use_signal(|| false);
    // The stored key fills the field again after a save or a reload.
    use_effect(use_reactive!(|stored| sort.set(stored)));
    let save_id = id.clone();
    let save = move |_| {
        let columns: Vec<String> = sort()
            .split(',')
            .map(|c| c.trim().to_string())
            .filter(|c| !c.is_empty())
            .collect();
        let id = save_id.clone();
        spawn(async move {
            match api::pipelines::set_compact_sort(&id, columns).await {
                Ok(_) => {
                    error.set(None);
                    toasts::success(t!("pipe-saved").to_string());
                    on_change.call(());
                }
                Err(e) => error.set(Some(localize(&e))),
            }
        });
    };
    let compact = move |_| {
        let id = id.clone();
        busy.set(true);
        spawn(async move {
            match api::pipelines::compact_table(&id).await {
                Ok(_) => {
                    error.set(None);
                    toasts::success(t!("pipe-table-compact-started").to_string());
                    on_change.call(());
                }
                Err(e) => error.set(Some(localize(&e))),
            }
            busy.set(false);
        });
    };
    // A wide table would turn the help into a wall of names: show the first few.
    let mut columns = table
        .columns
        .iter()
        .take(8)
        .map(|c| c.name.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    if table.columns.len() > 8 {
        columns.push_str(", …");
    }
    let last = match &table.compacted_at {
        Some(at) => t!("pipe-table-compacted-at", at: short_time(at)).to_string(),
        None => t!("pipe-table-never-compacted").to_string(),
    };
    rsx! {
        section { class: "{PANEL} space-y-3 p-3", "data-testid": "table-compaction",
            h2 { class: "text-sm font-semibold text-ink", {t!("pipe-table-compaction")} }
            p { class: "text-sm text-ink",
                {t!("pipe-table-files", files : table.files, small : table.small_files)}
            }
            p { class: FIELD_HELP, "{last}" }
            if let Some(e) = error() {
                p { class: FIELD_ERROR, "{e}" }
            }
            if can("datasets:write") {
                div {
                    label { class: FIELD_LABEL, r#for: "table-compact-sort",
                        {t!("pipe-table-compact-sort")}
                    }
                    p { class: FIELD_HELP, {t!("pipe-table-compact-sort-help", columns : columns)} }
                    div { class: "flex items-center gap-2",
                        input {
                            id: "table-compact-sort",
                            class: INPUT,
                            value: "{sort}",
                            oninput: move |e| sort.set(e.value()),
                        }
                        button { class: BTN_SECONDARY_SM, onclick: save, {t!("pipe-save")} }
                    }
                }
            }
            if can("datasets:compact") && table.small_files >= 2 {
                div {
                    button {
                        class: BTN_SECONDARY_SM,
                        disabled: busy(),
                        onclick: compact,
                        {t!("pipe-table-compact-now")}
                    }
                }
            }
        }
    }
}

#[component]
fn VersionLine(version: DatasetTransaction, on_read: EventHandler<String>) -> Element {
    let v = version;
    let (label, good, bad) = match v.state {
        DatasetTransactionState::Committed => (t!("pipe-version-committed"), true, false),
        DatasetTransactionState::Open => (t!("pipe-version-open"), false, false),
        DatasetTransactionState::Aborted => (t!("pipe-version-aborted"), false, true),
    };
    let at = v.committed_at.clone();
    let run = v
        .pipeline
        .clone()
        .filter(|_| can("pipelines:read"))
        .and_then(|w| Some((w.pipeline_ref, w.run_id?)));
    let mut run_open = use_signal(|| false);
    rsx! {
        li { class: "space-y-1 px-3 py-2 text-sm",
            div { class: "flex flex-wrap items-center gap-2",
                span { class: "{BADGE} {tone(good, bad)}", "{label}" }
                if v.kind == DatasetTransactionKind::Compact {
                    span { class: "{BADGE} {tone(false, false)}", {t!("pipe-version-compaction")} }
                }
                span { class: "text-ink", {t!("pipe-rows", n : v.rows)} }
                span { class: "text-xs text-slate",
                    "{short_time(at.as_deref().unwrap_or(&v.created_at))}"
                }
                if run.is_some() {
                    button {
                        class: "text-xs text-slate underline hover:text-ink",
                        r#type: "button",
                        "aria-expanded": "{run_open()}",
                        "data-testid": "table-version-run-toggle",
                        onclick: move |_| run_open.toggle(),
                        if run_open() {
                            {t!("pipe-version-run-hide")}
                        } else {
                            {t!("pipe-version-run-show")}
                        }
                    }
                }
                if let Some(at) = at {
                    button {
                        class: "{BTN_SECONDARY_SM} ml-auto",
                        onclick: move |_| on_read.call(at.clone()),
                        {t!("pipe-version-read")}
                    }
                }
            }
            if let Some(code) = v.code.clone() {
                p { class: "text-xs text-alarm", "{code_label(&code, None)}" }
            }
            for (i, c) in v.checks.iter().enumerate() {
                p {
                    key: "{i}",
                    class: if c.passed { "text-xs text-slate" } else { "text-xs text-alarm" },
                    "{check_line(c)}"
                }
            }
            if let Some((pipeline_ref, run_id)) = run.filter(|_| run_open()) {
                VersionRun { pipeline_ref, run_id }
            }
        }
    }
}

/// The run that wrote a version (D1229), as its pipeline's journal shows it.
#[component]
fn VersionRun(pipeline_ref: String, run_id: String) -> Element {
    let key = pipeline_ref.clone();
    let line = use_resource(move || {
        let (key, run_id) = (key.clone(), run_id.clone());
        async move { api::pipelines::run_line(&key, &run_id).await }
    });
    rsx! {
        div {
            class: "border-l border-line pl-3",
            "data-testid": "table-version-run",
            match &*line.read() {
                Some(Ok(runs)) => rsx! {
                    super::studio::RunList { pipeline_id: pipeline_ref.clone(), runs: runs.clone() }
                    Link {
                        class: "text-xs text-slate underline hover:text-ink",
                        to: super::pipeline_route(&pipeline_ref),
                        {t!("pipe-version-run-pipeline")}
                    }
                },
                Some(Err(e)) => rsx! {
                    p { class: FIELD_ERROR, {localize(e)} }
                },
                None => rsx! {},
            }
        }
    }
}
