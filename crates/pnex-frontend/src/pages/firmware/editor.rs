use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::firmware::{
    CompileDiagnostic, FirmwareCheckStatus, FirmwareProjectDetail, SaveFirmwareRevision,
    SourceViolation,
};

use super::chip_label;
use super::panels::{ApiPanel, LibChips, LibPanel, RevisionsDrawer};
use crate::api;
use crate::components::code_editing::CodeLang;
use crate::components::code_highlight::{AreaHandle, FunctionCodeEditor, LineMark, MarkSeverity};
use crate::components::editor_shell::{
    Chip, ConflictDialog, EditorDock, EditorShell, EditorStatus, LogView, StatusTone,
};
use crate::components::icons;
use crate::components::ui::{BTN_PRIMARY_SM, BTN_SECONDARY_SM};
use crate::state::toasts;
use crate::util;

/// Poll period of a running check.
const CHECK_POLL_MS: u64 = 2000;

/// What the right drawer shows; one panel at a time.
#[derive(Clone, Copy, PartialEq)]
enum Panel {
    Libs,
    Api,
    History,
}

/// Editor of one project in the common shell: name, `main.cpp`, catalog libraries, revisions,
/// compile-only check (its output in the bottom dock). Remounted by `key`. The server truth replaces the
/// local fields from the detail the API returns (initial GET, PATCH
/// response, re-GET the author asks for after a 409) — never from a refetching resource, whose
/// stale value would be applied as the new state.
#[component]
pub(super) fn FirmwareEditor(project_id: i64, can_write: bool, on_back: Callback<()>) -> Element {
    let detail = use_resource(move || async move { api::firmware::detail(project_id).await });

    let mut name = use_signal(String::new);
    let mut code = use_signal(String::new);
    let mut libs = use_signal(Vec::<String>::new);
    let mut loaded = use_signal(|| None::<FirmwareProjectDetail>);
    let mut apply = move |d: FirmwareProjectDetail| {
        name.set(d.name.clone());
        code.set(d.main_cpp.clone());
        libs.set(d.lib_deps.clone());
        loaded.set(Some(d));
    };
    use_effect(move || {
        let Some(Ok(d)) = &*detail.read() else { return };
        if loaded.peek().is_none() {
            apply(d.clone());
        }
    });

    let mut violations = use_signal(Vec::<SourceViolation>::new);
    let mut check = use_signal(|| None::<FirmwareCheckStatus>);
    let mut checking = use_signal(|| false);
    let mut saving = use_signal(|| false);
    let mut panel = use_signal(|| None::<Panel>);
    let mut toggle = move |p: Panel| panel.set(if panel() == Some(p) { None } else { Some(p) });
    let mut output_open = use_signal(|| false);

    // Insert-at-caret bridge (API reference snippets, #include lines).
    let mut insert_req: Signal<Option<(u64, String)>> = use_signal(|| None);
    let editor_area: Signal<Option<AreaHandle>> = use_signal(|| None);
    let mut insert_gen = use_signal(|| 0u64);
    let mut insert_at_caret = move |text: String| {
        insert_gen.with_mut(|g| *g += 1);
        insert_req.set(Some((insert_gen(), text)));
    };

    let dirty = loaded()
        .is_some_and(|d| code() != d.main_cpp || libs() != d.lib_deps || name().trim() != d.name);

    // Compile-only check of the saved revision, polled until it settles.
    let mut run_check = move || {
        checking.set(true);
        check.set(None);
        spawn(async move {
            let check_id = match api::firmware::start_check(project_id).await {
                Ok(id) => {
                    output_open.set(true);
                    id
                }
                Err(err) => {
                    checking.set(false);
                    toasts::error(err);
                    return;
                }
            };
            loop {
                util::sleep(std::time::Duration::from_millis(CHECK_POLL_MS)).await;
                match api::firmware::check_status(project_id, &check_id).await {
                    Ok(status) => {
                        let done = !matches!(status.status.as_str(), "queued" | "running");
                        check.set(Some(status));
                        if done {
                            break;
                        }
                    }
                    Err(err) => {
                        toasts::error(err);
                        break;
                    }
                }
            }
            checking.set(false);
        });
    };

    // Save (new revision when content changed), optionally chained with a
    // check — « Verify » always compiles the saved revision.
    // `overwrite`: the author keeps their version over the one saved meanwhile; it goes whole.
    let mut conflict = use_signal(|| None::<bool>);
    let mut save = move |then_check: bool, overwrite: bool| {
        let Some(base) = loaded() else { return };
        if !dirty && !overwrite {
            if then_check {
                run_check();
            }
            return;
        }
        let sent = (name(), code(), libs());
        let mut params = SaveFirmwareRevision {
            expected_revision_number: base.current_revision_number,
            main_cpp: (overwrite || code() != base.main_cpp).then(&*code),
            lib_deps: (overwrite || libs() != base.lib_deps).then(&*libs),
            name: (overwrite || name().trim() != base.name).then(|| name().trim().to_string()),
            description: None,
            note: None,
        };
        saving.set(true);
        spawn(async move {
            if overwrite {
                match api::firmware::detail(project_id).await {
                    Ok(now) => params.expected_revision_number = now.current_revision_number,
                    Err(err) => {
                        toasts::error(err);
                        saving.set(false);
                        return;
                    }
                }
            }
            match api::firmware::save(project_id, params).await {
                Ok(fresh) => {
                    violations.set(Vec::new());
                    toasts::success("toast-firmware-saved");
                    // What was typed while it saved stays on screen, still to save.
                    if (name(), code(), libs()) == sent {
                        apply(fresh);
                    } else {
                        loaded.set(Some(fresh));
                    }
                    if then_check {
                        run_check();
                    }
                }
                Err(err) if err.is_version_conflict() => conflict.set(Some(then_check)),
                Err(err) => {
                    let found = api::firmware::source_violations(&err);
                    if !found.is_empty() {
                        output_open.set(true);
                    }
                    violations.set(found);
                    toasts::error(err);
                }
            }
            saving.set(false);
        });
    };

    let format_code = move |_| {
        let current = code();
        let formatted = crate::components::code_editing::reindent(&current, CodeLang::Cpp);
        if formatted != current {
            code.set(formatted);
        }
    };

    // Gutter marks: guard violations, then compiler diagnostics of the
    // sketch (errors win over warnings on the same line).
    let mut marks: Vec<LineMark> = violations()
        .iter()
        .map(|v| LineMark {
            line: v.line,
            severity: MarkSeverity::Error,
        })
        .collect();
    if let Some(status) = check() {
        for d in status
            .diagnostics
            .iter()
            .filter(|d| d.in_sketch && d.severity != "note")
        {
            if marks.iter().any(|m| m.line == d.line) {
                continue;
            }
            let severity = if d.severity == "error" {
                MarkSeverity::Error
            } else {
                MarkSeverity::Warning
            };
            marks.push(LineMark {
                line: d.line,
                severity,
            });
        }
    }

    let chip = loaded()
        .map(|d| d.chip_family.name().to_string())
        .unwrap_or_default();
    let revision = loaded().map(|d| d.current_revision_number).unwrap_or(0);
    let code_value = code();

    rsx! {
        EditorShell {
            on_back,
            title: name(),
            on_rename: can_write.then(|| Callback::new(move |v: String| name.set(v))),
            status:
            if dirty {
                EditorStatus::new(StatusTone::Amber, t!("firmware-dirty").to_string())
            } else {
                EditorStatus::new(StatusTone::Slate, t!("eshell-status-saved").to_string())
            },
            subtitle: format!("r{revision}"),
            extra_chips: rsx! {
                Chip { tone: StatusTone::Slate, label: chip_label(&chip).to_string() }
            },
            actions: rsx! {
                button {
                    class: BTN_SECONDARY_SM,
                    aria_pressed: panel() == Some(Panel::History),
                    onclick: move |_| toggle(Panel::History),
                    icons::History { class: "h-4 w-4" }
                    {t!("firmware-history")}
                }
                button {
                    class: BTN_SECONDARY_SM,
                    disabled: checking() || saving() || (dirty && !can_write),
                    onclick: move |_| save(true, false),
                    icons::CheckCircle { class: "h-4 w-4" }
                    if dirty {
                        {t!("firmware-save-and-verify")}
                    } else {
                        {t!("firmware-verify")}
                    }
                }
                if can_write {
                    button {
                        class: BTN_PRIMARY_SM,
                        disabled: !dirty || saving(),
                        onclick: move |_| save(false, false),
                        icons::Save { class: "h-4 w-4" }
                        {t!("firmware-save")}
                    }
                }
            },
            canvas: rsx! {
                div { class: "flex h-full flex-col bg-surface",
                    div { class: "flex shrink-0 flex-wrap items-center gap-2 border-b border-line px-3 py-1.5",
                        span { class: "font-mono text-sm text-slate", "src/main.cpp" }
                        LibChips { selected: libs, readonly: !can_write }
                        if can_write {
                            button {
                                class: BTN_SECONDARY_SM,
                                aria_pressed: panel() == Some(Panel::Libs),
                                onclick: move |_| toggle(Panel::Libs),
                                {t!("firmware-menu-lib")}
                            }
                            button {
                                class: BTN_SECONDARY_SM,
                                aria_pressed: panel() == Some(Panel::Api),
                                onclick: move |_| toggle(Panel::Api),
                                {t!("firmware-menu-api")}
                            }
                            button { class: BTN_SECONDARY_SM, onclick: format_code, {t!("firmware-format")} }
                        }
                    }
                    div { class: "min-h-0 flex-1",
                        FunctionCodeEditor {
                            value: code_value,
                            language: CodeLang::Cpp,
                            readonly: !can_write,
                            oninput: move |v: String| code.set(v),
                            marks,
                            insert_request: insert_req,
                            area: editor_area,
                        }
                    }
                    EditorDock {
                        title: t!("firmware-output").to_string(),
                        status: rsx! {
                            CheckStatus { violations: violations().len(), check: check(), checking: checking() }
                        },
                        open: output_open,
                        CheckOutput { violations: violations(), check: check() }
                    }
                }
            },
        }
        if let Some(then_check) = conflict() {
            ConflictDialog {
                on_reload: move |_| {
                    conflict.set(None);
                    spawn(async move {
                        match api::firmware::detail(project_id).await {
                            Ok(fresh) => apply(fresh),
                            Err(err) => toasts::error(err),
                        }
                    });
                },
                on_overwrite: move |_| {
                    conflict.set(None);
                    save(then_check, true);
                },
                on_close: move |_| conflict.set(None),
            }
        }
        match panel() {
            Some(Panel::Libs) => rsx! {
                LibPanel {
                    chip,
                    selected: libs,
                    on_include: move |header: String| insert_at_caret(format!("#include <{header}>\n")),
                    on_close: move |_| panel.set(None),
                }
            },
            Some(Panel::Api) => rsx! {
                ApiPanel {
                    on_insert: move |snippet: String| insert_at_caret(snippet),
                    on_close: move |_| panel.set(None),
                }
            },
            Some(Panel::History) => rsx! {
                RevisionsDrawer {
                    project_id,
                    current_revision: revision,
                    on_close: move |_| panel.set(None),
                    on_load: move |(main_cpp, lib_deps): (String, Vec<String>)| {
                        code.set(main_cpp);
                        libs.set(lib_deps);
                        panel.set(None);
                    },
                }
            },
            None => rsx! {},
        }
    }
}

/// Keeps the sidebar logo gerbe lit while mounted: a compile is polled, so
/// between two requests the in-flight count would drop to zero.
#[component]
fn HoldBusy() -> Element {
    use_hook(|| std::rc::Rc::new(crate::state::ui::InFlight::start()));
    rsx! {}
}

/// What the user acts on: the sketch diagnostics first, then errors from other
/// files; library warnings and notes are noise (not the user's code).
fn relevant(status: &FirmwareCheckStatus) -> Vec<CompileDiagnostic> {
    let (mut own, other): (Vec<_>, Vec<_>) = status
        .diagnostics
        .iter()
        .cloned()
        .partition(|d| d.in_sketch);
    own.retain(|d| d.severity != "note");
    own.extend(other.into_iter().filter(|d| d.severity == "error"));
    own
}

/// One line of state in the dock header: refused source, then the last check.
#[component]
fn CheckStatus(violations: usize, check: Option<FirmwareCheckStatus>, checking: bool) -> Element {
    if violations > 0 {
        return rsx! {
            span { class: "truncate text-red-700", {t!("firmware-check-refused", count : violations)} }
        };
    }
    let state = check.as_ref().map(|c| c.status.as_str().to_string());
    let revision = check.as_ref().map(|c| c.revision_number).unwrap_or(0);
    let warnings = check.as_ref().map(|c| relevant(c).len()).unwrap_or(0);
    match state.as_deref() {
        Some("succeeded") => rsx! {
            icons::CheckCircle { class: "h-4 w-4 shrink-0 text-green-800" }
            span { class: "truncate text-green-800", {t!("firmware-check-ok", revision : revision)} }
            if warnings > 0 {
                span { class: "shrink-0 text-amber-700",
                    {t!("firmware-check-warnings", count : warnings)}
                }
            }
        },
        Some("failed") => rsx! {
            span { class: "truncate font-semibold text-red-700",
                {t!("firmware-check-failed", revision : revision)}
            }
        },
        Some("queued" | "running") => rsx! {
            HoldBusy {}
            {t!("firmware-check-running")}
        },
        Some(_) => rsx! {
            span { class: "truncate font-semibold text-red-700", {t!("firmware-check-error")} }
        },
        None if checking => rsx! {
            HoldBusy {}
            {t!("firmware-check-running")}
        },
        None => rsx! {
            span { class: "truncate", {t!("firmware-check-hint")} }
        },
    }
}

/// Dock body: refused lines, diagnostics, then the compiler log.
#[component]
fn CheckOutput(violations: Vec<SourceViolation>, check: Option<FirmwareCheckStatus>) -> Element {
    if !violations.is_empty() {
        return rsx! {
            for v in violations {
                div { class: "flex gap-2 text-sm text-red-700",
                    b { class: "font-mono", {v.line.to_string()} }
                    {
                        crate::api::error_i18n::resolve(&pnex_core::err_codes::fluent_key(&v.code), None)
                    }
                }
            }
        };
    }
    let Some(status) = check else {
        return rsx! {
            p { class: "text-sm text-slate", {t!("firmware-output-empty")} }
        };
    };
    let found = relevant(&status);
    rsx! {
        if !found.is_empty() {
            div { class: "mb-2 space-y-1 border-b border-line pb-2 font-mono text-xs",
                for d in found {
                    div { class: if d.severity == "error" { "text-red-700" } else { "text-amber-700" },
                        b { class: "mr-2", {format!("{}:{}", d.file, d.line)} }
                        span { class: "break-words", {d.message.clone()} }
                    }
                }
            }
        }
        LogView { text: status.log_tail }
    }
}
