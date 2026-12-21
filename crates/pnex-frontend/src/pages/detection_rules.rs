//! Page `/detection-rules` (detection-rules.md D1460): the Sigma rules of the org, and the
//! editor of one (`?id=`): its YAML beside a try on one event.

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::detection::{
    manifest, parse, with_enabled, with_exception, with_rule, with_test, DetectionException,
    DetectionLevel, DetectionRule, DetectionTestCase, DetectionTestResult, DetectionUpstream,
    DetectionViolation, SwitchedDetectionRules,
};

use crate::api;
use crate::api::error::ApiError;
use crate::api::error_i18n::localize;
use crate::app::Route;
use crate::components::code_editing::CodeLang;
use crate::components::code_highlight::FunctionCodeEditor;
use crate::components::confirm::ConfirmDialog;
use crate::components::crud::filters::{FilterBar, LabelFilterInput, SearchInput};
use crate::components::crud::form::FormDialog;
use crate::components::crud::layout::{ListLayout, DANGER_BTN};
use crate::components::crud::pager::{ListPager, PAGE_SIZE};
use crate::components::crud::states::ListStates;
use crate::components::crud::table::{Column, DataTable, RowKey};
use crate::components::detection_fields::level_label;
use crate::components::editor_shell::{EditorShell, EditorStatus, StatusTone};
use crate::components::icons;
use crate::components::labels_editor::{use_row_labels, LabelChips, LabelsButton};
use crate::components::ui::{
    BTN_PRIMARY_SM, BTN_SECONDARY_SM, FIELD_ERROR, FIELD_HELP, FIELD_LABEL, INPUT,
};
use crate::components::versions_drawer::{VersionRow, VersionsDrawer};
use crate::state::access::can;
use crate::state::toasts;

/// What a new rule starts from, for the person to paste over or go on from.
const STARTER: &str = "title: Security log cleared
description: Someone cleared the security log of a Windows machine.
author:
logsource:
    product: windows
    service: security
detection:
    selection:
        EventID: 1102
    condition: selection
level: high
tags:
    - attack.t1070.001
";
const STARTER_EVENT: &str = "{\n  \"EventID\": 1102\n}\n";

fn open(id: String) {
    navigator().push(Route::DetectionRules { id });
}

fn state_label(on: bool) -> String {
    if on {
        t!("detect-on")
    } else {
        t!("detect-off")
    }
    .to_string()
}

/// A problem in words, then those of the Sigma reader, which are in English.
fn violation_text(v: &DetectionViolation) -> String {
    let (head, value) = v.code.split_once(':').unwrap_or((&v.code, ""));
    let rule = match head {
        "yaml" => t!("detect-wrong-yaml"),
        "sigma" => t!("detect-wrong-sigma"),
        "one_rule" => t!("detect-wrong-one-rule"),
        "missing" => t!("detect-wrong-missing", names : value.to_string()),
        "max_regex" => t!("detect-wrong-max-regex", max : value.to_string()),
        "max_wildcard" => t!("detect-wrong-max-wildcard", max : value.to_string()),
        "max_field" => t!("detect-wrong-max-field", max : value.to_string()),
        "max_bytes" => t!("detect-wrong-max-bytes"),
        "expected" => t!("detect-wrong-expected", value : value.to_string()),
        "immutable" => t!("detect-wrong-immutable"),
        "by_hand" => t!("detect-switch-by-hand"),
        "chain" => t!("detect-wrong-chain"),
        "chain_exceptions" => t!("detect-wrong-chain-exceptions"),
        "chain_window" => t!("detect-wrong-chain-window"),
        "chain_rules" => t!("detect-wrong-chain-rules", names : value.to_string()),
        "excepted" => t!("detect-wrong-test-excepted"),
        "missed" => t!("detect-wrong-test-missed"),
        "found" => t!("detect-wrong-test-found"),
        _ => t!("detect-wrong-value"),
    };
    let mut out = format!("{} : {rule}", v.path);
    if let Some(m) = &v.message {
        out.push('\n');
        out.push_str(m);
    }
    out
}

/// What is wrong, one line per problem of the document, or the error itself.
fn problems(e: &ApiError) -> Vec<String> {
    let found = e.violations().cloned().unwrap_or_default();
    match serde_json::from_value::<Vec<DetectionViolation>>(found) {
        Ok(v) if !v.is_empty() => v.iter().map(violation_text).collect(),
        _ => vec![localize(e)],
    }
}

/// What became of the rules turned on or off together.
#[component]
fn Switched(done: SwitchedDetectionRules) -> Element {
    rsx! {
        section {
            class: "space-y-2 mb-4 rounded-md border border-line bg-surface px-4 py-3 text-sm text-ink",
            role: "status",
            "data-testid": "detection-switched",
            p { {t!("detect-all-changed", count : done.changed)} }
            if done.refused > 0 {
                p { {t!("detect-all-refused", count : done.refused)} }
                ul { class: "max-h-64 space-y-2 overflow-y-auto",
                    for p in done.problems {
                        li { key: "{p.key}", class: "break-words",
                            span { class: "font-medium", "{p.name}" }
                            for (i, v) in p.violations.iter().enumerate() {
                                p {
                                    key: "{i}",
                                    class: "whitespace-pre-wrap text-slate",
                                    "{violation_text(v)}"
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// What the source of a rule did since the org took it, if anything.
fn source_note(u: &DetectionUpstream) -> Option<String> {
    if u.gone {
        Some(t!("detect-source-gone").to_string())
    } else if u.newer.is_some() {
        Some(t!("detect-source-newer").to_string())
    } else {
        None
    }
}

#[component]
pub fn DetectionRules(id: String) -> Element {
    if id.is_empty() {
        rsx! {
            RuleList {}
        }
    } else {
        rsx! {
            // A key counts in a list only: a copy opens on its own text.
            for id in [id] {
                RuleEditor { key: "{id}", id: id.clone() }
            }
        }
    }
}

#[component]
fn RuleList() -> Element {
    let mut reload = use_signal(|| 0u32);
    let mut adding = use_signal(|| false);
    let mut removing = use_signal(|| None::<DetectionRule>);
    let mut page = use_signal(|| 0i64);
    let filter_label = use_signal(String::new);
    let search = use_signal(String::new);
    let mut level = use_signal(String::new);
    let mut enabled = use_signal(String::new);
    let tag = use_signal(String::new);
    // The rules to turn on (or off) together, once confirmed, and what became of them.
    let mut switching = use_signal(|| None::<(bool, i64)>);
    let mut switched = use_signal(|| None::<SwitchedDetectionRules>);
    let mut busy = use_signal(|| false);
    let list = use_resource(move || {
        let (label, term, level, enabled, tag, page) =
            (filter_label(), search(), level(), enabled(), tag(), page());
        async move {
            let _ = reload();
            let filters = [
                ("label", &*label),
                ("search", &*term),
                ("level", &*level),
                ("enabled", &*enabled),
                ("tag", &*tag),
            ];
            api::detection_rules::page(&filters, page, PAGE_SIZE).await
        }
    });
    let row_labels = use_row_labels(
        pnex_core::resources::KIND_DETECTION_RULE,
        move || match &*list.read() {
            Some(Ok(p)) => p.results.iter().map(|r| r.id.clone()).collect(),
            _ => Vec::new(),
        },
    );
    let (state, rows, count) = match &*list.read() {
        None => (None, Vec::new(), 0),
        Some(Ok(p)) => (Some(Ok(())), p.results.clone(), p.count),
        Some(Err(e)) => (Some(Err(e.clone())), Vec::new(), 0),
    };
    let can_write = can("detections:write");
    let can_delete = can("detections:delete");
    let columns = vec![
        Column::new(t!("pipe-col-name").to_string(), move |r: &DetectionRule| {
            let labels = row_labels.get(&r.id).cloned().unwrap_or_default();
            rsx! {
                span { class: "font-medium text-ink break-words", "{r.name}" }
                if !r.author.is_empty() {
                    p { class: "text-sm text-slate break-words", "{r.author}" }
                }
                LabelChips { labels }
            }
        }),
        Column::new(t!("detect-col-level").to_string(), |r: &DetectionRule| {
            rsx! { "{level_label(r.level)}" }
        }),
        Column::new(t!("detect-col-source").to_string(), |r: &DetectionRule| {
            rsx! {
                span { class: "break-words", "{r.source}" }
            }
        })
        .secondary(),
        Column::new(t!("rules-col-state").to_string(), |r: &DetectionRule| {
            let note = r.upstream.as_ref().and_then(source_note);
            rsx! {
                "{state_label(r.enabled)}"
                if let Some(n) = note {
                    p { class: "text-sm text-amber-800", "{n}" }
                }
            }
        }),
        Column::new(String::new(), move |r: &DetectionRule| {
            let row = r.clone();
            let id = r.id.clone();
            rsx! {
                span { class: "inline-flex flex-col items-stretch gap-2 md:flex-row md:items-center",
                    span { onclick: move |e: MouseEvent| e.stop_propagation(),
                        LabelsButton {
                            kind: pnex_core::resources::KIND_DETECTION_RULE.to_string(),
                            id,
                            can_write,
                            on_changed: move |_| reload.with_mut(|r| *r += 1),
                        }
                    }
                    if can_delete {
                        button {
                            class: DANGER_BTN,
                            r#type: "button",
                            onclick: move |e: MouseEvent| {
                                e.stop_propagation();
                                removing.set(Some(row.clone()));
                            },
                            {t!("common-delete")}
                        }
                    }
                }
            }
        })
        .header_sr_only()
        .actions(),
    ];
    rsx! {
        ListLayout {
            title: t!("detect-title").to_string(),
            subtitle: Some(t!("detect-subtitle").to_string()),
            can_write,
            add_label: Some(t!("detect-add").to_string()),
            on_add: move |_| adding.set(true),
            on_refresh: move |_| reload.with_mut(|r| *r += 1),
            actions: rsx! {
                Link { class: BTN_SECONDARY_SM, to: Route::DetectionCoveragePage {}, {t!("detect-coverage")} }
            },
            filters: rsx! {
                FilterBar {
                    SearchInput {
                        placeholder: t!("detect-search").to_string(),
                        value: search,
                        on_submit: move |_| {},
                        page: Some(page),
                    }
                    select {
                        class: INPUT,
                        aria_label: t!("detect-col-level").to_string(),
                        onchange: move |e| {
                            page.set(0);
                            level.set(e.value());
                        },
                        option { value: "", selected: level.read().is_empty(), {t!("detect-any-level")} }
                        for l in DetectionLevel::ALL {
                            option {
                                key: "{l.as_str()}",
                                value: "{l.as_str()}",
                                selected: level() == l.as_str(),
                                "{level_label(l)}"
                            }
                        }
                    }
                    select {
                        class: INPUT,
                        aria_label: t!("rules-col-state").to_string(),
                        onchange: move |e| {
                            page.set(0);
                            enabled.set(e.value());
                        },
                        option { value: "", selected: enabled.read().is_empty(), {t!("detect-any-state")} }
                        for (value, on) in [("true", true), ("false", false)] {
                            option {
                                key: "{value}",
                                value: "{value}",
                                selected: enabled() == value,
                                "{state_label(on)}"
                            }
                        }
                    }
                    SearchInput {
                        placeholder: t!("detect-technique").to_string(),
                        value: tag,
                        on_submit: move |_| {},
                        page: Some(page),
                    }
                    LabelFilterInput {
                        placeholder: t!("resources-label-filter-placeholder").to_string(),
                        value: filter_label,
                        on_submit: move |_| {
                            page.set(0);
                            reload.with_mut(|r| *r += 1);
                        },
                    }
                }
            },
            // The rules just turned on leave a list that shows those that are off.
            if let Some(done) = switched() {
                Switched { done }
            }
            ListStates {
                state,
                is_empty: rows.is_empty(),
                empty_message: t!("detect-empty").to_string(),
                div { class: "space-y-4",
                    if can_write && !enabled.read().is_empty() {
                        button {
                            class: BTN_SECONDARY_SM,
                            r#type: "button",
                            disabled: busy(),
                            "data-testid": "detection-switch-all",
                            onclick: move |_| switching.set(Some((enabled() == "false", count))),
                            if enabled() == "false" {
                                {t!("detect-all-on", count : count)}
                            } else {
                                {t!("detect-all-off", count : count)}
                            }
                        }
                    }
                    DataTable {
                        columns,
                        rows,
                        row_key: RowKey::new(|r: &DetectionRule| r.id.clone()),
                        manifest: "DetectionRule",
                        on_row_click: move |id: String| open(id),
                    }
                    ListPager { count, page }
                }
            }
        }
        if let Some((on, count)) = switching() {
            ConfirmDialog {
                title:
                if on {
                    t!("detect-all-on", count : count).to_string()
                } else {
                    t!("detect-all-off", count : count).to_string()
                },
                message:
                if on {
                    t!("detect-all-on-message").to_string()
                } else {
                    t!("detect-all-off-message").to_string()
                },
                confirm_label:
                if on {
                    t!("detect-turn-on").to_string()
                } else {
                    t!("detect-turn-off").to_string()
                },
                on_cancel: move |_| switching.set(None),
                on_confirm: move |_| {
                    switching.set(None);
                    busy.set(true);
                    let (label, term, level, tag) = (
                        filter_label.peek().clone(),
                        search.peek().clone(),
                        level.peek().clone(),
                        tag.peek().clone(),
                    );
                    spawn(async move {
                        let filters = [
                            ("label", &*label),
                            ("search", &*term),
                            ("level", &*level),
                            ("tag", &*tag),
                        ];
                        match api::detection_rules::switch(&filters, on, count).await {
                            Ok(done) => switched.set(Some(done)),
                            Err(e) => toasts::error(localize(&e)),
                        }
                        busy.set(false);
                        page.set(0);
                        reload.with_mut(|r| *r += 1);
                    });
                },
            }
        }
        if adding() {
            NewRule { on_close: move |_| adding.set(false) }
        }
        if let Some(r) = removing() {
            ConfirmDialog {
                title: t!("detect-delete-title").to_string(),
                message: t!("detect-delete-message", name : r.name.clone()).to_string(),
                confirm_label: t!("common-delete").to_string(),
                on_cancel: move |_| removing.set(None),
                on_confirm: move |_| {
                    let id = r.id.clone();
                    removing.set(None);
                    spawn(async move {
                        match api::detection_rules::delete(&id).await {
                            Ok(()) => reload.with_mut(|r| *r += 1),
                            Err(e) => toasts::error(localize(&e)),
                        }
                    });
                },
            }
        }
    }
}

/// A Sigma rule, pasted or written over the example.
#[component]
fn NewRule(on_close: EventHandler<()>) -> Element {
    let mut text = use_signal(|| STARTER.to_string());
    let mut busy = use_signal(|| false);
    let mut wrong = use_signal(Vec::<String>::new);
    let submit = move |_| {
        let document = text.peek().clone();
        busy.set(true);
        wrong.set(Vec::new());
        spawn(async move {
            match api::detection_rules::create(document).await {
                Ok(r) => open(r.id),
                Err(e) => wrong.set(problems(&e)),
            }
            busy.set(false);
        });
    };
    rsx! {
        FormDialog {
            title: t!("detect-add").to_string(),
            submit_label: t!("common-create").to_string(),
            on_close: move |_| on_close.call(()),
            on_submit: submit,
            busy: busy(),
            valid: !text.read().trim().is_empty(),
            div {
                label { class: FIELD_LABEL, r#for: "detect-text", {t!("detect-text")} }
                textarea {
                    id: "detect-text",
                    class: "{INPUT} font-mono text-sm",
                    rows: "16",
                    spellcheck: "false",
                    value: "{text}",
                    oninput: move |e| text.set(e.value()),
                }
                p { class: FIELD_HELP, {t!("detect-text-help")} }
            }
            for (i, w) in wrong.read().iter().enumerate() {
                p {
                    key: "{i}",
                    class: "{FIELD_ERROR} whitespace-pre-wrap break-words",
                    role: "alert",
                    "{w}"
                }
            }
        }
    }
}

#[component]
fn RuleEditor(id: String) -> Element {
    let mut base = use_signal(|| None::<DetectionRule>);
    let mut text = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let mut versions = use_signal(|| false);
    let mut wrong = use_signal(Vec::<String>::new);
    let load = id.clone();
    let loaded = use_resource(move || {
        let id = load.clone();
        async move {
            api::detection_rules::get(&id).await.map(|r| {
                text.set(r.document.clone());
                base.set(Some(r));
            })
        }
    });
    let state = loaded.read().clone();
    let current = base.read().clone();
    let (Some(Ok(())), Some(rule)) = (&state, current) else {
        return rsx! {
            div { class: "p-6",
                ListStates {
                    state,
                    is_empty: false,
                    empty_message: String::new(),
                }
            }
        };
    };
    let can_write = can("detections:write");
    let dirty = *text.read() != rule.document;
    let version = rule.current_version_number;
    let on = rule.enabled;
    let status = if dirty {
        EditorStatus::new(StatusTone::Amber, t!("functions-dirty").to_string())
    } else if on {
        EditorStatus::new(StatusTone::Green, state_label(true))
    } else {
        EditorStatus::new(StatusTone::Slate, state_label(false))
    };
    let save_id = rule.id.clone();
    let save = use_callback(move |document: String| {
        let id = save_id.clone();
        busy.set(true);
        wrong.set(Vec::new());
        let shown = text.peek().clone();
        spawn(async move {
            match api::detection_rules::update(&id, version, document).await {
                Ok(r) => {
                    // What was typed while it saved stays on screen, still to save.
                    if *text.peek() == shown {
                        text.set(r.document.clone());
                    }
                    base.set(Some(r));
                    toasts::success("toast-detection-rule-saved");
                }
                // The text stays on screen: the author chooses what to do with it.
                Err(e) => wrong.set(problems(&e)),
            }
            busy.set(false);
        });
    });
    let switch = move |_| {
        let changed = with_enabled(&text.peek(), !on);
        match changed {
            Some(document) => save.call(document),
            None => wrong.set(vec![t!("detect-switch-by-hand").to_string()]),
        }
    };
    // A rule of its own, beside the one that follows its source.
    let copy = move |_| {
        let Ok(doc) = parse(&text.peek()) else {
            return;
        };
        let key: String = doc.metadata.name.chars().take(59).collect();
        let mut spec = doc.spec;
        spec.enabled = false;
        let document = manifest(&format!("{key}_copy"), &spec);
        busy.set(true);
        spawn(async move {
            match api::detection_rules::create(document).await {
                Ok(r) => open(r.id),
                Err(e) => wrong.set(problems(&e)),
            }
            busy.set(false);
        });
    };
    rsx! {
        EditorShell {
            on_back: move |_| open(String::new()),
            title: rule.name.clone(),
            status,
            version: Some(i64::from(version)),
            actions: rsx! {
                button {
                    class: BTN_SECONDARY_SM,
                    aria_pressed: versions(),
                    onclick: move |_| versions.toggle(),
                    icons::History { class: "h-4 w-4" }
                    {t!("functions-history")}
                }
                if can_write {
                    button { class: BTN_SECONDARY_SM, disabled: dirty || busy(), onclick: copy, {t!("detect-copy")} }
                    button { class: BTN_SECONDARY_SM, disabled: dirty || busy(), onclick: switch,
                        if on {
                            {t!("detect-turn-off")}
                        } else {
                            {t!("detect-turn-on")}
                        }
                    }
                    button {
                        class: BTN_PRIMARY_SM,
                        disabled: !dirty || busy(),
                        onclick: move |_| save.call(text.peek().clone()),
                        icons::Save { class: "h-4 w-4" }
                        {t!("common-save")}
                    }
                }
            },
            canvas: rsx! {
                div { class: "grid h-full grid-rows-2 lg:grid-cols-2 lg:grid-rows-1",
                    div { class: "flex min-h-0 min-w-0 flex-col border-b border-line lg:border-b-0 lg:border-r",
                        div { class: "min-h-0 flex-1",
                            FunctionCodeEditor {
                                value: text(),
                                language: CodeLang::Yaml,
                                readonly: !can_write,
                                label: t!("detect-document").to_string(),
                                oninput: move |v| text.set(v),
                            }
                        }
                        if !wrong.read().is_empty() {
                            ul {
                                class: "max-h-40 shrink-0 space-y-1 overflow-y-auto whitespace-pre-wrap break-words border-t border-line px-3 py-2 text-sm text-red-700",
                                role: "alert",
                                for (i, w) in wrong.read().iter().enumerate() {
                                    li { key: "{i}", "{w}" }
                                }
                            }
                        }
                    }
                    div { class: "min-h-0 min-w-0 space-y-6 overflow-y-auto bg-surface p-4",
                        if let Some(u) = rule.upstream.clone() {
                            Source {
                                upstream: u,
                                can_write,
                                on_take: move |newer: String| {
                                    let taken = with_rule(&text.peek(), &newer);
                                    if let Some(t) = taken {
                                        text.set(t);
                                    }
                                },
                            }
                        }
                        Facts { rule: rule.clone() }
                        Exceptions { document: text, can_write }
                        if can_write {
                            Try { document: text }
                        }
                    }
                }
            },
        }
        if versions() {
            Versions {
                id,
                active: version,
                can_write,
                on_close: move |_| versions.set(false),
                on_open: move |document| {
                    text.set(document);
                    versions.set(false);
                },
            }
        }
    }
}

/// The repository the rule follows, and the text it has now when the org has another.
#[component]
fn Source(upstream: DetectionUpstream, can_write: bool, on_take: EventHandler<String>) -> Element {
    let u = upstream;
    let note = source_note(&u);
    rsx! {
        section { class: "space-y-2 text-sm", "data-testid": "detection-source",
            p { class: "break-words text-slate",
                {
                    t!(
                        "detect-source", repository : u.repository.clone(), version : u.version
                        .clone(), path : u.path.clone()
                    )
                }
            }
            if u.modified {
                p { class: "text-slate", {t!("detect-source-modified")} }
            }
            if let Some(n) = note {
                div { class: "space-y-2 rounded-md bg-amber-50 px-3 py-2 text-amber-900",
                    p { "{n}" }
                    if let Some(newer) = u.newer.filter(|_| can_write && !u.gone) {
                        p { {t!("detect-source-take-help")} }
                        button {
                            class: BTN_SECONDARY_SM,
                            r#type: "button",
                            onclick: move |_| on_take.call(newer.clone()),
                            {t!("detect-source-take")}
                        }
                    }
                }
            }
        }
    }
}

/// What the saved rule says of itself; its author is named wherever it is shown.
#[component]
fn Facts(rule: DetectionRule) -> Element {
    let facts = [
        (t!("detect-col-level"), level_label(rule.level)),
        (t!("detect-col-source"), rule.source.clone()),
        (t!("detect-author"), rule.author.clone()),
        (t!("detect-tags"), rule.tags.join(", ")),
    ];
    rsx! {
        dl { class: "grid grid-cols-[auto_1fr] gap-x-4 gap-y-1 text-sm",
            for (label, value) in facts {
                if !value.is_empty() {
                    dt { key: "{label}", class: "text-slate", "{label}" }
                    dd { class: "min-w-0 break-words text-ink", "{value}" }
                }
            }
        }
    }
}

/// Days an exception lasts when nobody says more.
const EXCEPTION_DAYS: i64 = 90;

/// The exceptions of the text on screen, and one more to fill in.
#[component]
fn Exceptions(document: Signal<String>, can_write: bool) -> Element {
    let today = chrono::Utc::now().date_naive();
    let day = |d: chrono::NaiveDate| d.format("%Y-%m-%d").to_string();
    let now = day(today);
    let until = day(today + chrono::Duration::days(EXCEPTION_DAYS));
    let doc = parse(&document.read());
    let readable = doc.is_ok();
    let all = doc.map(|d| d.spec.exceptions).unwrap_or_default();
    let add = move |_| {
        let one = DetectionException {
            reason: t!("detect-exception-reason").to_string(),
            until: Some(until.clone()),
            filter: [
                (
                    "selection".to_string(),
                    serde_json::json!({ "User": "svc-backup" }),
                ),
                ("condition".to_string(), "not selection".into()),
            ]
            .into(),
        };
        let next = with_exception(&document.peek(), &one);
        match next {
            Some(text) => document.set(text),
            None => toasts::error(t!("detect-exception-by-hand").to_string()),
        }
    };
    rsx! {
        section { class: "space-y-2 text-sm", "data-testid": "detection-exceptions",
            h3 { class: FIELD_LABEL, {t!("detect-exceptions")} }
            if all.is_empty() {
                p { class: FIELD_HELP, {t!("detect-exceptions-none")} }
            }
            ul { class: "space-y-1",
                for (i, e) in all.into_iter().enumerate() {
                    li { key: "{i}", class: "break-words text-ink",
                        "{e.reason} "
                        span { class: "text-slate",
                            {
                                match e.until.clone() {
                                    None => t!("detect-exception-no-end").to_string(),
                                    Some(day) if e.holds(&now) => {
                                        t!("detect-exception-until", day : day).to_string()
                                    }
                                    Some(day) => t!("detect-exception-ended", day : day).to_string(),
                                }
                            }
                        }
                    }
                }
            }
            if can_write {
                button {
                    class: BTN_SECONDARY_SM,
                    r#type: "button",
                    disabled: !readable,
                    onclick: add,
                    {t!("detect-exception-add")}
                }
            }
        }
    }
}

/// The text on screen, saved or not, on one event.
#[component]
fn Try(mut document: Signal<String>) -> Element {
    let mut event = use_signal(|| STARTER_EVENT.to_string());
    let mut busy = use_signal(|| false);
    let mut found = use_signal(|| None::<Result<DetectionTestResult, Vec<String>>>);
    let read = serde_json::from_str::<serde_json::Value>(&event.read())
        .ok()
        .filter(|v| v.is_object());
    let valid = read.is_some();
    // The event becomes a test case of the text, which each save plays (D1476).
    let mut keep = move |matches: bool| {
        let Ok(event) = serde_json::from_str(&event.peek()) else {
            return;
        };
        let case = DetectionTestCase {
            name: String::new(),
            matches,
            event,
        };
        let next = with_test(&document.peek(), &case);
        match next {
            Some(text) => document.set(text),
            None => toasts::error(t!("detect-test-by-hand").to_string()),
        }
    };
    let run = move |_| {
        let Some(event) = read.clone() else { return };
        let document = document.peek().clone();
        busy.set(true);
        spawn(async move {
            let done = api::detection_rules::test(document, event).await;
            found.set(Some(done.map_err(|e| problems(&e))));
            busy.set(false);
        });
    };
    rsx! {
        section { class: "space-y-3",
            div {
                label { class: FIELD_LABEL, r#for: "detect-event", {t!("detect-event")} }
                textarea {
                    id: "detect-event",
                    class: "{INPUT} font-mono text-sm",
                    rows: "10",
                    spellcheck: "false",
                    value: "{event}",
                    oninput: move |e| {
                        event.set(e.value());
                        found.set(None);
                    },
                }
                if valid {
                    p { class: FIELD_HELP, {t!("detect-event-help")} }
                } else {
                    p { class: FIELD_ERROR, role: "alert", {t!("detect-event-json")} }
                }
            }
            button {
                class: BTN_SECONDARY_SM,
                r#type: "button",
                disabled: !valid || busy(),
                onclick: run,
                {t!("detect-try")}
            }
            div { role: "status", class: "space-y-2 text-sm",
                match &*found.read() {
                    None => rsx! {},
                    Some(Err(wrong)) => rsx! {
                        for (i, w) in wrong.iter().enumerate() {
                            p { key: "{i}", class: "{FIELD_ERROR} whitespace-pre-wrap break-words", "{w}" }
                        }
                    },
                    Some(Ok(r)) => rsx! {
                        p { class: "font-medium text-ink",
                            if r.matched {
                                {t!("detect-matched")}
                            } else if r.excepted {
                                {t!("detect-excepted")}
                            } else {
                                {t!("detect-not-matched")}
                            }
                        }
                        ul { class: "space-y-1",
                            for (i, m) in r.fields.iter().enumerate() {
                                li { key: "{i}", class: "break-words",
                                    code { class: "break-all", "{m.field} = {m.value}" }
                                }
                            }
                        }
                        if !r.missing.is_empty() {
                            p { class: "text-slate break-words", {t!("detect-missing", fields : r.missing.join(", "))} }
                        }
                        div { class: "flex flex-wrap gap-2",
                            button {
                                class: BTN_SECONDARY_SM,
                                r#type: "button",
                                onclick: move |_| keep(true),
                                {t!("detect-keep-found")}
                            }
                            button {
                                class: BTN_SECONDARY_SM,
                                r#type: "button",
                                onclick: move |_| keep(false),
                                {t!("detect-keep-quiet")}
                            }
                        }
                    },
                }
            }
        }
    }
}

#[component]
fn Versions(
    id: String,
    active: i32,
    can_write: bool,
    on_close: EventHandler<()>,
    on_open: EventHandler<String>,
) -> Element {
    let list = use_resource(move || {
        let id = id.clone();
        async move { api::detection_rules::versions(&id).await }
    });
    let rows = list.read().clone().map(|r| {
        r.map(|all| {
            all.into_iter()
                .map(|v| VersionRow {
                    version: v.version_number,
                    yaml: v.document,
                    created_at: v.created_at,
                    provenance: Some(v.provenance),
                    note: None,
                })
                .collect()
        })
    });
    rsx! {
        VersionsDrawer {
            rows,
            active_version: active,
            can_write,
            approve: None,
            on_close: move |_| on_close.call(()),
            on_open: move |row: VersionRow| on_open.call(row.yaml),
        }
    }
}
