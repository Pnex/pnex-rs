use super::*;
use crate::components::editor_shell::{
    Chip, ConflictDialog, EditorShell, EditorStatus, StatusTone,
};
use crate::components::side_drawer::SideDrawer;
use crate::components::ui::{BTN_PRIMARY_SM, BTN_SECONDARY_SM, FIELD_LABEL, INPUT};

/// What the right drawer shows; one panel at a time.
#[derive(Clone, Copy, PartialEq)]
enum Panel {
    Interface,
    Reference,
    Test,
    History,
    References,
}

/// Editor of a function in the common shell: the code fills the screen, the
/// interface (D497), the reference, the live test and the history open in the
/// right drawer. Remounted by `key` on
/// `fn_id`; the `generation` counter reloads the detail when the author drops their
/// version for the server's (409), and resets the fields.
#[component]
pub(super) fn FunctionEditor(fn_id: i64, can_write: bool, on_back: Callback<()>) -> Element {
    let mut generation = use_signal(|| 0u32);
    // Tagged with the generation it was fetched for: right after a bump the
    // resource still holds the previous detail, which must not be taken
    // for the reloaded one.
    let detail = use_resource(move || {
        let gen = generation();
        async move { (gen, api::functions::detail(fn_id).await) }
    });

    // Locally edited fields, initialised from the detail (once per
    // generation — the effect does not clobber input between two reloads).
    let mut name = use_signal(String::new);
    let mut description = use_signal(String::new);
    let mut code = use_signal(String::new);
    let mut sig = use_signal(FunctionSignature::default);
    let mut loaded = use_signal(|| None::<FunctionDetail>);
    let mut init_done = use_signal(|| None::<u32>);
    use_effect(move || {
        let Some((gen, Ok(d))) = &*detail.read() else {
            return;
        };
        let gen = *gen;
        if gen != generation() || init_done() == Some(gen) {
            return;
        }
        name.set(d.name.clone());
        description.set(d.description.clone().unwrap_or_default());
        code.set(d.code.clone());
        sig.set(signature_of(d));
        loaded.set(Some(d.clone()));
        init_done.set(Some(gen));
    });

    let mut panel = use_signal(|| None::<Panel>);

    // Live validation (compile-only, debounced) + reference/snippets.
    let mut server_diags: Signal<Vec<pnex_core::FunctionDiagnostic>> = use_signal(Vec::new);
    let mut validate_gen = use_signal(|| 0u64);
    let mut insert_req: Signal<Option<(u64, String)>> = use_signal(|| None);
    let editor_area: Signal<Option<AreaHandle>> = use_signal(|| None);
    let mut insert_gen = use_signal(|| 0u64);
    let mut insert_at_caret = move |text: String| {
        insert_gen.with_mut(|g| *g += 1);
        insert_req.set(Some((insert_gen(), text)));
    };

    // 700 ms debounce: only the latest generation writes; infra
    // errors (503) degrade silently (bar cleared, no toast).
    use_effect(move || {
        let current = code();
        validate_gen.with_mut(|g| *g += 1);
        let gen = validate_gen();
        let language = loaded().map(|d| d.language).unwrap_or_default();
        spawn(async move {
            util::sleep(std::time::Duration::from_millis(700)).await;
            if gen != validate_gen() {
                return;
            }
            match api::functions::validate(pnex_core::FunctionValidateRequest {
                language,
                code: current,
            })
            .await
            {
                Ok(resp) if gen == validate_gen() => server_diags.set(resp.diagnostics),
                _ => server_diags.set(Vec::new()),
            }
        });
    });

    // Test panel: raw values per input (converted at execution),
    // simulated incoming msg, result.
    let test_inputs = use_signal(BTreeMap::<String, String>::new);
    let test_msg = use_signal(|| "{}".to_string());
    let mut test_result = use_signal(|| None::<FunctionTestResponse>);
    let mut test_running = use_signal(|| false);

    // Dirty: comparison with the last loaded value (never a dirty signal
    // kept up to date — brick0 lesson "zero set in render").
    let dirty = loaded().is_some_and(|d| {
        code() != d.code
            || sig() != signature_of(&d)
            || name().trim() != d.name
            || description().trim() != d.description.clone().unwrap_or_default()
    });

    let mut saving = use_signal(|| false);
    let mut conflict = use_signal(|| false);
    // `overwrite`: the author keeps their version over the one saved meanwhile; it goes whole.
    let mut save = move |overwrite: bool| {
        if saving() {
            return;
        }
        let Some(base) = loaded() else { return };
        let sent = (name(), description(), code(), sig());
        let mut params_code = None;
        if overwrite || code() != base.code {
            params_code = Some(code());
        }
        let current = sig();
        let ports_changed = overwrite || current != signature_of(&base);
        let mut params_name = None;
        if overwrite || name().trim() != base.name {
            params_name = Some(name().trim().to_string());
        }
        let mut params_description = None;
        if overwrite || description().trim() != base.description.clone().unwrap_or_default() {
            let value = description().trim().to_string();
            params_description = Some(if value.is_empty() { None } else { Some(value) });
        }
        if params_code.is_none()
            && !ports_changed
            && params_name.is_none()
            && params_description.is_none()
        {
            return;
        }
        saving.set(true);
        spawn(async move {
            let expected = if overwrite {
                match api::functions::detail(fn_id).await {
                    Ok(d) => d.current_version_number,
                    Err(err) => {
                        toasts::error(err);
                        saving.set(false);
                        return;
                    }
                }
            } else {
                base.current_version_number
            };
            let params = pnex_core::SaveFunctionVersion {
                expected_version_number: expected,
                code: params_code,
                inputs: ports_changed.then(|| current.inputs.clone()),
                outputs: ports_changed.then(|| current.outputs.clone()),
                name: params_name,
                // Some(empty) = reset of the description on the server.
                description: params_description.map(|v| v.unwrap_or_default()),
                note: None,
            };
            match api::functions::save_version(fn_id, params).await {
                Ok(fresh) => {
                    toasts::success("toast-function-saved");
                    // What was typed while it saved stays on screen, still to save.
                    if (name(), description(), code(), sig()) == sent {
                        name.set(fresh.name.clone());
                        description.set(fresh.description.clone().unwrap_or_default());
                        code.set(fresh.code.clone());
                        sig.set(signature_of(&fresh));
                    }
                    loaded.set(Some(fresh));
                }
                Err(err) if err.is_version_conflict() => conflict.set(true),
                Err(err) => toasts::error(err),
            }
            saving.set(false);
        });
    };

    let mut toggle = move |p: Panel| {
        test_result.set(None);
        panel.set(if panel() == Some(p) { None } else { Some(p) });
    };

    // Test run: typed conversion of the raw values, ad-hoc code =
    // current content of the textarea (testable before save).
    let run_test = move |_| {
        let declared = sig();
        let mut inputs = BTreeMap::new();
        for input in &declared.inputs {
            let raw = test_inputs
                .read()
                .get(&input.name)
                .cloned()
                .unwrap_or_default();
            if raw.trim().is_empty() {
                continue;
            }
            let value = match input.ty {
                FunctionType::Number => match raw.trim().parse::<f64>() {
                    Ok(v) => serde_json::json!(v),
                    Err(_) => {
                        toasts::error(format!("{} : {raw}", t!("functions-test-number-invalid")));
                        return;
                    }
                },
                FunctionType::String => serde_json::json!(raw),
                FunctionType::Bool => serde_json::json!(raw.trim() == "true"),
                FunctionType::Any => match serde_json::from_str::<serde_json::Value>(raw.trim()) {
                    Ok(v) => v,
                    Err(_) => {
                        toasts::error(format!("{} : {raw}", t!("functions-test-json-invalid")));
                        return;
                    }
                },
            };
            inputs.insert(input.name.clone(), value);
        }
        let msg: serde_json::Value = match serde_json::from_str::<serde_json::Value>(&test_msg()) {
            Ok(v) if v.is_object() => v,
            Ok(_) => {
                toasts::error(t!("functions-test-msg-invalid").to_string());
                return;
            }
            Err(_) => {
                toasts::error(t!("functions-test-msg-invalid").to_string());
                return;
            }
        };
        let language = loaded().map(|d| d.language).unwrap_or_default();
        test_running.set(true);
        // The previous result must not pass for this run's while it executes.
        test_result.set(None);
        spawn(async move {
            let params = FunctionTestRequest {
                version_number: None,
                ad_hoc: Some(FunctionTestAdHoc {
                    language,
                    code: code(),
                    inputs: declared.inputs,
                    outputs: declared.outputs,
                }),
                inputs,
                msg: Some(msg),
            };
            match api::functions::test(fn_id, params).await {
                Ok(resp) => test_result.set(Some(resp)),
                Err(err) => toasts::error(err),
            }
            test_running.set(false);
        });
    };

    let detail_language = loaded().map(|d| d.language).unwrap_or(FunctionLanguage::Js);

    // "Format": full reindentation of the buffer (idempotent).
    let format_code = move |_| {
        let current = code();
        let formatted = crate::components::code_editing::reindent(&current, detail_language);
        if formatted != current {
            code.set(formatted);
        }
    };

    // Declaration of undeclared ports (chips + add all), type `any`.
    let declare_ports = move |names: Vec<(String, bool)>| {
        move |_| {
            let mut next = sig();
            for (name, is_input) in names.iter() {
                next = crate::components::function_ports::add_port(
                    &next,
                    *is_input,
                    name.clone(),
                    FunctionType::Any,
                );
            }
            sig.set(next);
        }
    };
    let detail_version = loaded().map(|d| d.current_version_number).unwrap_or(0);
    let description_value = description();
    let code_value = code();
    let sig_value = sig();
    let signature_inputs = sig_value.inputs.clone();
    let signature_outputs = sig_value.outputs.clone();
    let undeclared = crate::components::function_analysis::analyze_undeclared(
        &code_value,
        detail_language,
        &sig_value,
    );
    let marks: Vec<LineMark> = {
        let mut m: Vec<LineMark> = Vec::new();
        for d in server_diags() {
            if let Some(line) = d.line {
                m.push(LineMark {
                    line,
                    severity: MarkSeverity::Error,
                });
            }
        }
        for u in &undeclared {
            m.push(LineMark {
                line: u.first_line,
                severity: MarkSeverity::Warning,
            });
        }
        m
    };

    rsx! {
        EditorShell {
            on_back,
            title: name(),
            on_rename: can_write.then(|| Callback::new(move |v: String| name.set(v))),
            status:
            if dirty {
                EditorStatus::new(StatusTone::Amber, t!("functions-dirty").to_string())
            } else {
                EditorStatus::new(StatusTone::Slate, t!("eshell-status-saved").to_string())
            },
            version: detail_version,
            extra_chips: rsx! {
                Chip { tone: StatusTone::Slate, label: language_label(detail_language) }
            },
            actions: rsx! {
                button {
                    class: BTN_SECONDARY_SM,
                    aria_pressed: panel() == Some(Panel::Interface),
                    onclick: move |_| toggle(Panel::Interface),
                    {t!("functions-interface")}
                    span { class: "text-slate", "{signature_inputs.len()} / {signature_outputs.len()}" }
                }
                button {
                    class: BTN_SECONDARY_SM,
                    aria_pressed: panel() == Some(Panel::Test),
                    onclick: move |_| toggle(Panel::Test),
                    icons::Zap { class: "h-4 w-4" }
                    {t!("functions-test-open")}
                }
                button {
                    class: BTN_SECONDARY_SM,
                    aria_pressed: panel() == Some(Panel::History),
                    onclick: move |_| toggle(Panel::History),
                    icons::History { class: "h-4 w-4" }
                    {t!("functions-history")}
                }
                button {
                    class: BTN_SECONDARY_SM,
                    aria_pressed: panel() == Some(Panel::References),
                    onclick: move |_| toggle(Panel::References),
                    icons::Link { class: "h-4 w-4" }
                    {t!("refs-title")}
                }
                if can_write {
                    button {
                        class: BTN_PRIMARY_SM,
                        disabled: !dirty || saving(),
                        onclick: move |_| save(false),
                        icons::Save { class: "h-4 w-4" }
                        {t!("functions-save")}
                    }
                }
            },
            canvas: rsx! {
                div { class: "flex h-full flex-col bg-surface",
                    div { class: "flex shrink-0 items-center gap-2 overflow-x-auto border-b border-line px-3 py-1.5 *:shrink-0 *:whitespace-nowrap",
                        span { class: "truncate font-mono text-sm text-slate", "handle(inputs, msg)" }
                        if can_write {
                            button {
                                class: BTN_SECONDARY_SM,
                                aria_pressed: panel() == Some(Panel::Reference),
                                onclick: move |_| toggle(Panel::Reference),
                                {t!("functions-snippet")}
                            }
                            button { class: BTN_SECONDARY_SM, onclick: format_code, {t!("functions-format")} }
                        }
                    }
                    div { class: "min-h-0 flex-1",
                        FunctionCodeEditor {
                            value: code_value.clone(),
                            language: detail_language.into(),
                            readonly: !can_write,
                            oninput: move |v: String| code.set(v),
                            marks,
                            insert_request: insert_req,
                            area: editor_area,
                        }
                    }
                    // Diagnostics, at the bottom like a compiler output.
                    if !server_diags().is_empty() {
                        div { class: "max-h-40 shrink-0 overflow-y-auto border-t border-red-200 bg-red-50 px-3 py-2 text-sm text-red-800",
                            for d in server_diags() {
                                div { class: "flex gap-2 font-mono",
                                    if let Some(line) = d.line {
                                        b { "{line}" }
                                    }
                                    span { class: "break-words", "{d.message}" }
                                }
                            }
                        }
                    } else if !undeclared.is_empty() {
                        div { class: "flex shrink-0 flex-wrap items-center gap-2 border-t border-amber-200 bg-amber-50 px-3 py-2 text-sm text-amber-900",
                            {t!("functions-detected-title")}
                            for u in undeclared.clone() {
                                button {
                                    class: "rounded-md border border-amber-300 bg-surface px-2 py-0.5 font-mono text-sm hover:bg-amber-100 disabled:opacity-40",
                                    disabled: !can_write,
                                    onclick: declare_ports(vec![(u.name.clone(), u.kind == PortKind::Input)]),
                                    "+ {u.name}"
                                }
                            }
                            if can_write {
                                button {
                                    class: "shrink-0 font-semibold text-signal-700 hover:underline",
                                    onclick: declare_ports(
                                        undeclared.iter().map(|u| (u.name.clone(), u.kind == PortKind::Input)).collect(),
                                    ),
                                    {t!("functions-fix-all", count : undeclared.len())}
                                }
                            }
                        }
                    }
                }
            },
        }
        if conflict() {
            ConflictDialog {
                on_reload: move |_| {
                    conflict.set(false);
                    generation.with_mut(|g| *g += 1);
                },
                on_overwrite: move |_| {
                    conflict.set(false);
                    save(true);
                },
                on_close: move |_| conflict.set(false),
            }
        }
        match panel() {
            Some(Panel::Interface) => rsx! {
                SideDrawer {
                    title: t!("functions-interface").to_string(),
                    on_close: move |_| panel.set(None),
                    div { class: "space-y-4 p-4",
                        label { class: "block",
                            span { class: FIELD_LABEL, {t!("functions-field-description")} }
                            textarea {
                                class: "{INPUT} h-16",
                                placeholder: t!("functions-description-placeholder").to_string(),
                                value: "{description_value}",
                                disabled: !can_write,
                                oninput: move |event| description.set(event.value()),
                            }
                        }
                        FunctionPortsPanel {
                            sig: sig_value,
                            readonly: !can_write,
                            onedit: move |v: FunctionSignature| sig.set(v),
                        }
                        FunctionNodePreview {
                            name: name(),
                            language: detail_language,
                            version: detail_version,
                            inputs: signature_inputs,
                            outputs: signature_outputs,
                        }
                    }
                }
            },
            Some(Panel::Reference) => rsx! {
                FunctionsReference {
                    lang: detail_language,
                    oninsert: move |snippet: String| insert_at_caret(snippet),
                    onclose: move |_| panel.set(None),
                }
            },
            Some(Panel::Test) => rsx! {
                FunctionTestPanel {
                    on_close: move |_| {
                        panel.set(None);
                        test_result.set(None);
                    },
                    inputs: signature_inputs,
                    outputs: signature_outputs,
                    test_inputs,
                    test_msg,
                    test_result,
                    test_running,
                    run_test,
                }
            },
            Some(Panel::References) => rsx! {
                SideDrawer { title: t!("refs-title").to_string(), on_close: move |_| panel.set(None),
                    div { class: "p-4",
                        crate::components::references::ReferencesPanel { path: format!("/api/v1/functions/{fn_id}/references") }
                    }
                }
            },
            Some(Panel::History) => rsx! {
                FunctionVersionsDrawer {
                    fn_id,
                    current_version: detail_version,
                    can_write,
                    on_close: move |_| panel.set(None),
                    on_load: move |(loaded_code, loaded_sig): (String, FunctionSignature)| {
                        code.set(loaded_code);
                        sig.set(loaded_sig);
                        panel.set(None);
                    },
                }
            },
            None => rsx! {},
        }
    }
}

/// Declared interface of the loaded version.
fn signature_of(d: &FunctionDetail) -> FunctionSignature {
    FunctionSignature {
        inputs: d.inputs.clone(),
        outputs: d.outputs.clone(),
    }
}
