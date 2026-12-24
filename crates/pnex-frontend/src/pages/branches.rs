//! Page `/branches` (ontology-evolution.md D1449): definitions changed together. The list, then
//! one branch: its changes in order, each agreed alone, and the merge once all are agreed.
//! A change in conflict keeps the version a person chooses.

use std::collections::BTreeMap;

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::ontology::branch::{
    BranchChange, BranchChangeInput, BranchChangeKind, BranchInput, BranchMergeInput, BranchStatus,
    BranchView, Keep,
};
use pnex_core::ontology::proposal::{DecisionKind, ProposalStatus};
use serde_json::{json, Value};

use crate::api;
use crate::app::Route;
use crate::components::badges::date_label;
use crate::components::crud::form::FormDialog;
use crate::components::crud::layout::ListLayout;
use crate::components::crud::pager::{page_slice, ListPager};
use crate::components::crud::states::ListStates;
use crate::components::crud::table::{Column, DataTable, RowKey};
use crate::components::ui::{BTN_GHOST, BTN_SECONDARY, BTN_SECONDARY_SM, FIELD_LABEL, INPUT};
use crate::state::access::can;
use crate::state::toasts;

fn status_label(s: BranchStatus) -> String {
    match s {
        BranchStatus::Open => t!("branch-status-open"),
        BranchStatus::Submitted => t!("branch-status-submitted"),
        BranchStatus::Merged => t!("branch-status-merged"),
        BranchStatus::Discarded => t!("branch-status-discarded"),
    }
    .to_string()
}

fn kind_label(k: BranchChangeKind) -> String {
    match k {
        BranchChangeKind::Type => t!("branch-kind-type"),
        BranchChangeKind::LinkType => t!("branch-kind-link-type"),
        BranchChangeKind::Flow => t!("branch-kind-flow"),
        BranchChangeKind::App => t!("branch-kind-app"),
    }
    .to_string()
}

fn change_status(s: ProposalStatus) -> String {
    match s {
        ProposalStatus::Draft => t!("branch-change-draft"),
        ProposalStatus::Proposed => t!("branch-change-proposed"),
        ProposalStatus::Accepted => t!("branch-change-accepted"),
        ProposalStatus::Rejected => t!("branch-change-rejected"),
        _ => t!("branch-change-replaced"),
    }
    .to_string()
}

#[component]
pub fn Branches(id: String) -> Element {
    let mut reload = use_signal(|| 0u32);
    let on_refresh = move |_| reload.with_mut(|r| *r += 1);
    if !id.is_empty() {
        return rsx! {
            Detail {
                key: "{id}",
                id: id.clone(),
                reload: reload(),
                on_refresh,
            }
        };
    }
    let list = use_resource(move || async move {
        let _ = reload();
        api::ontology::branches().await
    });
    let mut creating = use_signal(|| false);
    let mut name = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let page = use_signal(|| 0i64);
    let all = list.read().clone().and_then(Result::ok).unwrap_or_default();
    let state = list.read().clone().map(|r| r.map(|_| ()));
    let columns = vec![
        Column::new(t!("branch-col-name").to_string(), |b: &BranchView| {
            rsx! {
                span { class: "font-medium text-ink break-words", "{b.name}" }
            }
        }),
        Column::new(t!("branch-col-status").to_string(), |b: &BranchView| {
            let label = status_label(b.status);
            rsx! { "{label}" }
        }),
        Column::new(t!("branch-col-changes").to_string(), |b: &BranchView| {
            rsx! {
                span { class: "tabular-nums", "{b.change_count}" }
            }
        }),
        Column::new(t!("branch-col-expires").to_string(), |b: &BranchView| {
            let at = date_label(&b.expires_at);
            rsx! { "{at}" }
        }),
    ];
    let count = all.len() as i64;
    rsx! {
        ListLayout {
            title: t!("branch-title").to_string(),
            subtitle: Some(t!("branch-subtitle").to_string()),
            can_write: can("ontology.schema:write"),
            add_label: Some(t!("branch-create").to_string()),
            on_add: move |_| {
                name.set(String::new());
                creating.set(true);
            },
            on_refresh,
            ListStates {
                state,
                is_empty: all.is_empty(),
                empty_message: t!("branch-empty").to_string(),
                DataTable {
                    columns,
                    rows: page_slice(&all, page()),
                    row_key: RowKey::new(|b: &BranchView| b.id.clone()),
                    on_row_click: move |id: String| {
                        navigator().push(Route::Branches { id });
                    },
                }
                ListPager { count, page }
            }
        }
        if creating() {
            FormDialog {
                title: t!("branch-create").to_string(),
                submit_label: t!("common-create").to_string(),
                busy: busy(),
                valid: !name().trim().is_empty(),
                on_close: move |_| creating.set(false),
                on_submit: move |_| {
                    busy.set(true);
                    let input = BranchInput { name: name() };
                    spawn(async move {
                        match api::ontology::create_branch(&input).await {
                            Ok(v) => {
                                creating.set(false);
                                navigator().push(Route::Branches { id: v.id });
                            }
                            Err(e) => toasts::error(e),
                        }
                        busy.set(false);
                    });
                },
                label { class: FIELD_LABEL, r#for: "branch-name", {t!("branch-name")} }
                input {
                    id: "branch-name",
                    class: INPUT,
                    maxlength: "200",
                    value: "{name}",
                    oninput: move |e| name.set(e.value()),
                }
            }
        }
    }
}

#[component]
fn Detail(id: String, reload: u32, on_refresh: Callback<()>) -> Element {
    let mut changed = use_signal(|| 0u32);
    let key = id.clone();
    let read = use_resource(use_reactive!(|key, reload| async move {
        let _ = (reload, changed());
        api::ontology::branch(&key).await
    }));
    let mut adding = use_signal(|| false);
    let mut busy = use_signal(|| false);
    let mut keep = use_signal(BTreeMap::<String, Keep>::new);
    let v = match &*read.read() {
        Some(Ok(v)) => Some(v.clone()),
        _ => None,
    };
    let state = read.read().clone().map(|r| r.map(|_| ()));
    let write = can("ontology.schema:write");
    let remove = can("ontology.schema:delete");
    let open = v.as_ref().is_some_and(|v| v.status == BranchStatus::Open);
    let submitted = v
        .as_ref()
        .is_some_and(|v| v.status == BranchStatus::Submitted);
    let all_agreed = v.as_ref().is_some_and(|v| {
        v.changes.iter().all(|c| {
            matches!(
                c.status,
                ProposalStatus::Accepted | ProposalStatus::Rejected
            )
        })
    });
    let title = v.as_ref().map(|v| v.name.clone()).unwrap_or_default();
    let subtitle = v.as_ref().map(|v| status_label(v.status));
    let branch_id = id.clone();
    let act = use_callback(move |verb: &'static str| {
        let id = branch_id.clone();
        busy.set(true);
        spawn(async move {
            let r = match verb {
                "discard" => api::ontology::discard_branch(&id).await.map(|_| ()),
                "merge" => {
                    let input = BranchMergeInput { keep: keep() };
                    api::ontology::merge_branch(&id, &input).await.map(|_| ())
                }
                verb => api::ontology::branch_move(&id, verb).await.map(|_| ()),
            };
            match r {
                Ok(()) => {
                    toasts::success("toast-saved");
                    changed += 1;
                }
                Err(e) => toasts::error(e),
            }
            busy.set(false);
        });
    });
    let decide = use_callback(move |(change, decision): (String, DecisionKind)| {
        spawn(async move {
            match api::proposals::decide(&change, decision, None, None, None).await {
                Ok(_) => changed += 1,
                Err(e) => toasts::error(e),
            }
        });
    });
    rsx! {
        ListLayout {
            title,
            subtitle,
            can_write: false,
            on_back: move |_| {
                navigator()
                    .push(Route::Branches {
                        id: String::new(),
                    });
            },
            on_refresh: move |_| on_refresh.call(()),
            actions: rsx! {
                if write && open {
                    button {
                        class: BTN_SECONDARY,
                        r#type: "button",
                        "data-testid": "branch-add",
                        onclick: move |_| adding.set(true),
                        {t!("branch-add")}
                    }
                    button {
                        class: BTN_SECONDARY,
                        r#type: "button",
                        disabled: busy() || v.as_ref().is_none_or(|v| v.changes.is_empty()),
                        "data-testid": "branch-submit",
                        onclick: move |_| act.call("submit"),
                        {t!("branch-submit")}
                    }
                }
                if write && submitted {
                    button {
                        class: BTN_SECONDARY,
                        r#type: "button",
                        disabled: busy() || !all_agreed,
                        "data-testid": "branch-merge",
                        onclick: move |_| act.call("merge"),
                        {t!("branch-merge")}
                    }
                    button {
                        class: BTN_GHOST,
                        r#type: "button",
                        disabled: busy(),
                        onclick: move |_| act.call("reopen"),
                        {t!("branch-reopen")}
                    }
                }
                if write && (open || submitted) {
                    button {
                        class: BTN_GHOST,
                        r#type: "button",
                        disabled: busy(),
                        onclick: move |_| act.call("discard"),
                        {t!("branch-discard")}
                    }
                }
            },
            ListStates { state, is_empty: false, empty_message: String::new(),
                if let Some(v) = v.clone() {
                    div { class: "space-y-4",
                        p { class: "text-sm text-slate",
                            {
                                match v.status {
                                    BranchStatus::Open => t!("branch-open-help", at : date_label(& v.expires_at)),
                                    BranchStatus::Submitted => t!("branch-submitted-help"),
                                    BranchStatus::Merged => t!("branch-merged-help"),
                                    BranchStatus::Discarded => t!("branch-discarded-help"),
                                }
                            }
                        }
                        if v.changes.is_empty() {
                            p { class: "text-sm text-slate", {t!("branch-no-changes")} }
                        }
                        ol {
                            class: "space-y-3",
                            "data-testid": "branch-changes",
                            for (i, c) in v.changes.iter().cloned().enumerate() {
                                ChangeItem {
                                    key: "{c.id}",
                                    number: i + 1,
                                    branch: v.id.clone(),
                                    change: c.clone(),
                                    may_remove: remove && open,
                                    may_decide: submitted,
                                    keep: keep().get(&c.id).copied(),
                                    on_keep: move |(id, k): (String, Keep)| {
                                        keep.with_mut(|m| m.insert(id, k));
                                    },
                                    on_decide: move |d| decide.call(d),
                                    on_removed: move |_| changed += 1,
                                }
                            }
                        }
                    }
                }
            }
        }
        if adding() {
            AddChange {
                branch: id.clone(),
                on_close: move |_| adding.set(false),
                on_done: move |_| changed += 1,
            }
        }
    }
}

#[component]
fn ChangeItem(
    number: usize,
    branch: String,
    change: BranchChange,
    may_remove: bool,
    may_decide: bool,
    keep: Option<Keep>,
    on_keep: Callback<(String, Keep)>,
    on_decide: Callback<(String, DecisionKind)>,
    on_removed: Callback<()>,
) -> Element {
    let c = change;
    let may_decide = may_decide && can(c.kind.permission()) && c.status == ProposalStatus::Proposed;
    let help = t!(
        "branch-conflict-help",
        base: c.base_version.to_string(),
        current: c.current_version.to_string()
    );
    let kind = kind_label(c.kind);
    let status = change_status(c.status);
    let text = serde_json::to_string_pretty(&c.def).unwrap_or_default();
    let conflict = c.conflict() && c.status != ProposalStatus::Rejected;
    let (id_a, id_r, id_k, id_m) = (c.id.clone(), c.id.clone(), c.id.clone(), c.id.clone());
    let remove_id = c.id.clone();
    rsx! {
        li { class: "rounded-lg border border-line bg-white p-3 space-y-2 text-sm",
            div { class: "flex flex-wrap items-center justify-between gap-3",
                p { class: "text-ink break-words",
                    span { class: "mr-2 tabular-nums text-slate", "{number}." }
                    span { class: "font-medium", "{kind}" }
                    " · {c.key} · "
                    span { class: "text-slate", "{status}" }
                }
                div { class: "flex gap-2",
                    if may_decide {
                        button {
                            class: BTN_SECONDARY_SM,
                            r#type: "button",
                            onclick: move |_| on_decide.call((id_a.clone(), DecisionKind::Accept)),
                            {t!("branch-change-accept")}
                        }
                        button {
                            class: BTN_SECONDARY_SM,
                            r#type: "button",
                            onclick: move |_| on_decide.call((id_r.clone(), DecisionKind::Reject)),
                            {t!("branch-change-reject")}
                        }
                    }
                    if may_remove {
                        button {
                            class: BTN_SECONDARY_SM,
                            r#type: "button",
                            onclick: move |_| {
                                let (b, ch) = (branch.clone(), remove_id.clone());
                                spawn(async move {
                                    match api::ontology::remove_branch_change(&b, &ch).await {
                                        Ok(_) => on_removed.call(()),
                                        Err(e) => toasts::error(e),
                                    }
                                });
                            },
                            {t!("branch-remove")}
                        }
                    }
                }
            }
            if conflict {
                div {
                    class: "rounded-md bg-amber-50 p-2 space-y-2",
                    "data-testid": "branch-conflict",
                    p { class: "text-ink", "{help}" }
                    div { class: "flex flex-wrap gap-4",
                        label { class: "flex items-center gap-2",
                            input {
                                r#type: "radio",
                                name: "keep-{c.id}",
                                checked: keep == Some(Keep::Branch),
                                onchange: move |_| on_keep.call((id_k.clone(), Keep::Branch)),
                            }
                            {t!("branch-keep-branch")}
                        }
                        label { class: "flex items-center gap-2",
                            input {
                                r#type: "radio",
                                name: "keep-{c.id}",
                                checked: keep == Some(Keep::Main),
                                onchange: move |_| on_keep.call((id_m.clone(), Keep::Main)),
                            }
                            {t!("branch-keep-main")}
                        }
                    }
                }
            }
            if !c.def.is_null() {
                details {
                    summary { class: "cursor-pointer text-signal-700", {t!("branch-change-see")} }
                    pre { class: "mt-2 max-h-80 overflow-auto rounded-md bg-gray-50 p-2 text-xs",
                        "{text}"
                    }
                }
            }
        }
    }
}

/// Starts from the current definition of what is changed, then the person edits it.
async fn current_def(kind: BranchChangeKind, key: String) -> Option<Value> {
    match kind {
        BranchChangeKind::Type => {
            let t = api::ontology::get_type(&key).await.ok()?;
            Some(json!({ "def": t.def }))
        }
        BranchChangeKind::LinkType => {
            let all = api::ontology::link_types().await.ok()?;
            let l = all.into_iter().find(|l| l.def.key == key)?;
            Some(json!({ "def": l.def }))
        }
        BranchChangeKind::Flow => {
            let f = api::flows::detail(key.parse().ok()?).await.ok()?;
            Some(json!({ "graph": f.graph, "name": f.name }))
        }
        BranchChangeKind::App => {
            let a = api::apps::get(&key).await.ok()?;
            let mut v = serde_json::to_value(&a).ok()?;
            let keep = [
                "key",
                "name",
                "description",
                "service_account_id",
                "scope",
                "object_sets",
                "actions",
            ];
            v.as_object_mut()?.retain(|k, _| keep.contains(&k.as_str()));
            Some(v)
        }
    }
}

#[component]
fn AddChange(branch: String, on_close: Callback<()>, on_done: Callback<()>) -> Element {
    let mut kind = use_signal(|| BranchChangeKind::Type);
    let mut key = use_signal(String::new);
    let mut text = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let parsed = serde_json::from_str::<Value>(&text()).ok();
    let valid = !key().trim().is_empty() && parsed.as_ref().is_some_and(Value::is_object);
    let kinds = [
        BranchChangeKind::Type,
        BranchChangeKind::LinkType,
        BranchChangeKind::Flow,
        BranchChangeKind::App,
    ];
    rsx! {
        FormDialog {
            title: t!("branch-add").to_string(),
            submit_label: t!("branch-add").to_string(),
            busy: busy(),
            valid,
            on_close: move |_| on_close.call(()),
            on_submit: move |_| {
                let def = match parsed.clone() {
                    Some(d) => d,
                    None => return,
                };
                let input = BranchChangeInput {
                    kind: kind(),
                    key: key().trim().to_string(),
                    def,
                };
                let branch = branch.clone();
                busy.set(true);
                spawn(async move {
                    match api::ontology::change_in_branch(&branch, &input).await {
                        Ok(_) => {
                            on_done.call(());
                            on_close.call(());
                        }
                        Err(e) => toasts::error(e),
                    }
                    busy.set(false);
                });
            },
            label { class: FIELD_LABEL, r#for: "branch-kind", {t!("branch-change-kind")} }
            select {
                id: "branch-kind",
                class: INPUT,
                onchange: move |e| {
                    if let Some(k) = BranchChangeKind::parse(&e.value()) {
                        kind.set(k);
                    }
                },
                for k in kinds {
                    option { value: "{k.as_str()}", selected: kind() == k, {kind_label(k)} }
                }
            }
            label { class: FIELD_LABEL, r#for: "branch-key", {t!("branch-change-key")} }
            div { class: "flex gap-2",
                input {
                    id: "branch-key",
                    class: INPUT,
                    value: "{key}",
                    oninput: move |e| key.set(e.value()),
                }
                button {
                    class: BTN_SECONDARY_SM,
                    r#type: "button",
                    disabled: key().trim().is_empty(),
                    onclick: move |_| {
                        let (k, at) = (kind(), key().trim().to_string());
                        spawn(async move {
                            match current_def(k, at).await {
                                Some(v) => text.set(serde_json::to_string_pretty(&v).unwrap_or_default()),
                                None => toasts::error("branch-change-none"),
                            }
                        });
                    },
                    {t!("branch-change-load")}
                }
            }
            p { class: "text-xs text-slate", {t!("branch-change-key-help")} }
            label { class: FIELD_LABEL, r#for: "branch-def", {t!("branch-change-def")} }
            textarea {
                id: "branch-def",
                class: "{INPUT} font-mono text-xs",
                rows: "14",
                value: "{text}",
                oninput: move |e| text.set(e.value()),
            }
        }
    }
}
