use super::helpers::*;
use super::*;

use crate::components::instruction_picker::{
    use_active_params, use_instructions, InstructionOptions,
};
use crate::components::ui::FIELD_LABEL;
use pnex_core::ai_instructions::{Instruction, InstructionKind};
use pnex_core::vision_ai::{
    LlmTextConfig, MediaFuseConfig, VisionCaptionConfig, CAPTION_PROMPT_MAX,
    DEFAULT_CAPTION_PROMPT, LLM_OUTPUT_CHARS, LLM_PROMPT_MAX,
};

// ─────────────── vision-caption / media-fuse (D195, D196) ───────────────

/// Description languages offered by the fusion form (`""` = automatic).
const FUSE_LANGUAGES: [&str; 8] = ["", "fr", "en", "es", "de", "it", "pt", "nl"];

fn patch_caption(cx: &mut EditorCx, f: impl FnOnce(&mut VisionCaptionConfig) + 'static) {
    patch_selected(cx, move |node: &mut FlowNode| {
        if let FlowNodeKind::VisionCaption { config } = &mut node.kind {
            f(config);
        }
    });
}

fn patch_fuse(cx: &mut EditorCx, f: impl FnOnce(&mut MediaFuseConfig) + 'static) {
    patch_selected(cx, move |node: &mut FlowNode| {
        if let FlowNodeKind::MediaFuse { config } = &mut node.kind {
            f(config);
        }
    });
}

/// Value of the "org default" option: never empty, or the browser shows the
/// first provider while the node keeps the default.
const DEFAULT_PROVIDER: &str = "default";

/// Option text of a provider: name, model, then the declared context and
/// prices (D1107); for an image node, the "not specified" mention.
fn provider_label(p: &pnex_core::LlmProvider, images: bool) -> String {
    let c = &p.capabilities;
    let mut out = format!("{} · {}", p.name, p.model);
    if let Some(n) = c.context_tokens {
        out.push_str(&format!(" · {}", t!("flows-ai-provider-context", n : n)));
    }
    if let (Some(cur), true) = (&c.currency, c.price_in.is_some() || c.price_out.is_some()) {
        let price = |v: Option<f64>| v.map_or("?".to_string(), |v| v.to_string());
        out.push_str(&format!(
            " · {}",
            t!(
                "flows-ai-provider-price",
                price_in : price(c.price_in),
                price_out : price(c.price_out),
                currency : cur.clone()
            )
        ));
    }
    if images && c.images.is_none() {
        out.push_str(&format!(" · {}", t!("flows-ai-provider-images-unset")));
    }
    out
}

/// "LLM provider" select of the AI nodes (D1070): the org default first,
/// then every provider of the org with its model and capabilities. An
/// image node (`images`) hides the providers declared without images
/// (D1108), unless the node already names one.
#[component]
fn ProviderField(
    current: Option<uuid::Uuid>,
    can_write: bool,
    #[props(default)] images: bool,
    on_pick: EventHandler<Option<uuid::Uuid>>,
) -> Element {
    let providers = use_resource(|| async {
        if !crate::state::access::can("ai.providers:read") {
            return None;
        }
        crate::api::ai::providers().await.ok()
    });
    let list = providers.value().read().clone().flatten();
    // A chosen provider deleted since: shown as such, the call fails until changed.
    let missing = current.filter(|id| {
        list.as_ref()
            .is_some_and(|l| !l.iter().any(|p| p.id == *id))
    });
    rsx! {
        label { class: "block",
            span { class: FIELD_LABEL, {t!("flows-ai-provider")} }
            select {
                class: "w-full px-2 py-1 border border-gray-300 rounded-lg text-sm",
                disabled: !can_write,
                onchange: move |event| on_pick.call(event.value().parse().ok()),
                option { value: DEFAULT_PROVIDER, selected: current.is_none(),
                    {t!("flows-ai-provider-default")}
                }
                for p in list.unwrap_or_default()
                    .into_iter()
                    .filter(|p| {
                        !images || p.capabilities.images != Some(false) || current == Some(p.id)
                    })
                {
                    option {
                        key: "{p.id}",
                        value: "{p.id}",
                        selected: current == Some(p.id),
                        {provider_label(&p, images)}
                    }
                }
                if let Some(id) = missing {
                    option { value: "{id}", selected: true, {t!("flows-ai-provider-missing")} }
                }
            }
            span { class: "text-xs text-gray-500 mt-1 block", {t!("flows-ai-provider-hint")} }
        }
    }
}

/// Skill whose active version guides the text (flow-engine.md D1137).
#[component]
fn SkillField(current: String, can_write: bool, on_pick: EventHandler<String>) -> Element {
    let list = use_instructions(InstructionKind::Skill);
    rsx! {
        label { class: "block",
            span { class: FIELD_LABEL, {t!("flows-llm-skill")} }
            select {
                class: "w-full px-2 py-1 border border-gray-300 rounded-lg text-sm",
                disabled: !can_write,
                onchange: move |event| on_pick.call(event.value()),
                option { value: "", selected: current.is_empty(), {t!("flows-llm-skill-none")} }
                InstructionOptions {
                    list,
                    current: current.clone(),
                    missing: t!("flows-llm-skill-missing").to_string(),
                }
            }
            span { class: "text-xs text-gray-500 mt-1 block", {t!("flows-llm-skill-hint")} }
        }
    }
}

/// Where an AI node takes its task: its own text, or an org prompt and its values.
#[derive(Clone, PartialEq)]
struct PromptSource {
    prompt: String,
    prompt_ref: String,
    params: std::collections::BTreeMap<String, serde_json::Value>,
}

/// The task of the node: a text written here, or a prompt of the org with one value per
/// parameter (ai-instructions.md D1174, D1178).
#[component]
fn PromptField(
    config: PromptSource,
    can_write: bool,
    label: String,
    placeholder: String,
    max: usize,
    rows: u32,
    on_change: EventHandler<PromptSource>,
) -> Element {
    let list = use_instructions(InstructionKind::Prompt);
    // The text of the node, given back when the person leaves the org prompt.
    let mut kept = use_signal(|| config.prompt.clone());
    let by_ref = !config.prompt_ref.is_empty();
    let chosen = list
        .iter()
        .find(|p| p.name == config.prompt_ref || p.id == config.prompt_ref)
        .cloned();
    let params = use_active_params(chosen.clone()).unwrap_or_default();
    let current = chosen
        .as_ref()
        .map_or(config.prompt_ref.clone(), |p| p.name.clone());
    rsx! {
        label { class: "block",
            span { class: FIELD_LABEL, {label.clone()} }
            select {
                class: "w-full px-2 py-1 border border-gray-300 rounded-lg text-sm",
                "data-testid": "llm-prompt-source",
                disabled: !can_write,
                onchange: move |event| {
                    let name = event.value();
                    let text = kept.peek().clone();
                    on_change
                        .call(PromptSource {
                            prompt: if name.is_empty() { text } else { String::new() },
                            prompt_ref: name,
                            params: Default::default(),
                        });
                },
                option { value: "", selected: !by_ref, {t!("flows-llm-prompt-here")} }
                InstructionOptions {
                    list,
                    current,
                    missing: t!("flows-llm-prompt-missing").to_string(),
                }
            }
        }
        if by_ref {
            ParamSources {
                params,
                values: config.params.clone().into_iter().collect::<serde_json::Map<_, _>>(),
                can_write,
                on_change: {
                    let config = config.clone();
                    move |values: serde_json::Map<String, serde_json::Value>| {
                        on_change
                            .call(PromptSource {
                                params: values.into_iter().collect(),
                                ..config.clone()
                            });
                    }
                },
            }
            p { class: "text-xs text-gray-500", {t!("flows-llm-prompt-ref-hint")} }
            if let Some(p) = chosen {
                Link {
                    class: "text-xs text-signal-600 hover:underline",
                    to: crate::app::Route::Prompts {
                        id: p.id.clone(),
                    },
                    {t!("flows-llm-prompt-open")}
                }
            }
        } else {
            textarea {
                class: "w-full px-2 py-1.5 border border-gray-300 rounded-lg text-sm",
                aria_label: label,
                rows: "{rows}",
                maxlength: "{max}",
                disabled: !can_write,
                placeholder,
                value: "{config.prompt}",
                oninput: {
                    let config = config.clone();
                    move |event: FormEvent| {
                        let next = event.value();
                        kept.set(next.clone());
                        on_change
                            .call(PromptSource {
                                prompt: next,
                                ..config.clone()
                            });
                    }
                },
            }
            if can_write && !config.prompt.trim().is_empty()
                && crate::state::access::can("instructions:write")
            {
                ExtractPrompt { body: config.prompt.clone() }
            }
        }
    }
}

/// One field per parameter of a prompt: a fixed value, or a path of the message.
#[component]
pub(super) fn ParamSources(
    params: Vec<pnex_core::named_query::NamedParam>,
    values: serde_json::Map<String, serde_json::Value>,
    can_write: bool,
    on_change: EventHandler<serde_json::Map<String, serde_json::Value>>,
) -> Element {
    rsx! {
        for p in params {
            label { key: "{p.name}", class: "block",
                span { class: FIELD_LABEL,
                    span { class: "font-mono [overflow-wrap:anywhere]", {p.name.clone()} }
                    if p.optional {
                        span { class: "ml-1 font-normal text-slate", {t!("prompts-param-optional")} }
                    }
                }
                input {
                    class: "w-full px-2 py-1.5 border border-gray-300 rounded-lg text-sm",
                    r#type: "text",
                    placeholder: "$msg.payload.{p.name}",
                    value: values
                        .get(&p.name)
                        .map(|v| v.as_str().map_or_else(|| v.to_string(), String::from))
                        .unwrap_or_default(),
                    disabled: !can_write,
                    oninput: {
                        let (name, values) = (p.name.clone(), values.clone());
                        move |event: FormEvent| {
                            let mut next = values.clone();
                            let value = event.value();
                            if value.is_empty() {
                                next.remove(&name);
                            } else {
                                next.insert(name.clone(), value.into());
                            }
                            on_change.call(next);
                        }
                    },
                }
                if !p.description.is_empty() {
                    span { class: "text-xs text-gray-500 mt-1 block", {p.description.clone()} }
                }
            }
        }
    }
}

/// Files the text of the node as a prompt of the org. It is a draft: the node keeps its
/// own text until a person activates the prompt and picks it here.
#[component]
fn ExtractPrompt(body: String) -> Element {
    let mut open = use_signal(|| false);
    let mut name = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| Option::<crate::api::error::ApiError>::None);
    let mut filed = use_signal(|| Option::<Instruction>::None);
    let submit = move |_| {
        let body = body.clone();
        spawn(async move {
            busy.set(true);
            let input = pnex_core::ai_instructions::InstructionCreate {
                kind: InstructionKind::Prompt,
                name: name.peek().trim().to_string(),
                params: pnex_core::ai_instructions::params_in(&body, &[]),
                body,
                ..Default::default()
            };
            match crate::api::ai_instructions::create(&input).await {
                Ok(p) => {
                    error.set(None);
                    open.set(false);
                    filed.set(Some(p));
                }
                Err(e) => error.set(Some(e)),
            }
            busy.set(false);
        });
    };
    rsx! {
        if let Some(p) = filed() {
            p { class: "text-xs text-gray-500", role: "status",
                {t!("flows-llm-extract-done", name : p.name.clone())}
                " "
                Link {
                    class: "text-signal-600 hover:underline",
                    to: crate::app::Route::Prompts {
                        id: p.id.clone(),
                    },
                    {t!("flows-llm-prompt-open")}
                }
            }
        } else if open() {
            div { class: "space-y-2",
                label { class: "block",
                    span { class: FIELD_LABEL, {t!("flows-llm-extract-name")} }
                    input {
                        class: "w-full px-2 py-1.5 border border-gray-300 rounded-lg text-sm",
                        r#type: "text",
                        maxlength: "{pnex_core::ai_instructions::NAME_MAX}",
                        placeholder: "weekly-report",
                        value: "{name}",
                        oninput: move |event| name.set(event.value()),
                    }
                }
                p { class: "text-xs text-gray-500", {t!("flows-llm-extract-hint")} }
                if let Some(e) = error() {
                    p { class: "text-xs text-red-700", role: "alert",
                        {crate::api::error_i18n::localize(&e)}
                    }
                }
                div { class: "flex gap-2",
                    button {
                        class: crate::components::ui::BTN_PRIMARY,
                        r#type: "button",
                        disabled: busy() || name().trim().is_empty(),
                        onclick: submit,
                        {t!("flows-llm-extract-submit")}
                    }
                    button {
                        class: crate::components::ui::BTN_SECONDARY,
                        r#type: "button",
                        onclick: move |_| open.set(false),
                        {t!("common-cancel")}
                    }
                }
            }
        } else {
            button {
                class: crate::components::ui::BTN_GHOST,
                r#type: "button",
                onclick: move |_| open.set(true),
                {t!("flows-llm-extract")}
            }
        }
    }
}

/// Red frame on an invalid number field.
fn number_class(invalid: bool) -> &'static str {
    if invalid {
        "w-full px-2 py-1.5 border border-red-400 bg-red-50 rounded-lg text-sm"
    } else {
        "w-full px-2 py-1.5 border border-gray-300 rounded-lg text-sm"
    }
}

/// Caption inspector: prompt, interval per camera, crop of the best
/// detection, and the reminder that the image goes to the org provider.
#[component]
pub(super) fn VisionCaptionForm(
    mut cx: EditorCx,
    initial: VisionCaptionConfig,
    can_write: bool,
) -> Element {
    let mut interval_raw = use_signal(|| v_to_string(initial.min_interval_secs));
    let interval_now = interval_raw();
    let interval_invalid = parse_secs(&interval_now).is_none_or(|v| !(1.0..=86_400.0).contains(&v));
    let prompt_len = initial.prompt.chars().count();

    rsx! {
        div { class: "space-y-3",
            p { class: "text-xs text-gray-500", {t!("flows-caption-help")} }
            p { class: "text-xs text-amber-700", {t!("flows-caption-privacy")} }
            ProviderField {
                current: initial.provider_id,
                can_write,
                images: true,
                on_pick: move |id| patch_caption(&mut cx, move |c| c.provider_id = id),
            }
            PromptField {
                config: PromptSource {
                    prompt: initial.prompt.clone(),
                    prompt_ref: initial.prompt_ref.clone(),
                    params: initial.params.clone(),
                },
                can_write,
                label: t!("flows-caption-prompt").to_string(),
                placeholder: DEFAULT_CAPTION_PROMPT.to_string(),
                max: CAPTION_PROMPT_MAX,
                rows: 3,
                on_change: move |s: PromptSource| {
                    patch_caption(
                        &mut cx,
                        move |c| {
                            c.prompt = s.prompt;
                            c.prompt_ref = s.prompt_ref;
                            c.params = s.params;
                        },
                    )
                },
            }
            if initial.prompt_ref.is_empty() {
                p { class: "text-xs text-gray-500",
                    {t!("flows-caption-prompt-hint", count : prompt_len, max : CAPTION_PROMPT_MAX)}
                }
            }
            label { class: "block",
                span { class: FIELD_LABEL, {t!("flows-caption-interval")} }
                input {
                    class: number_class(interval_invalid),
                    r#type: "number",
                    min: "1",
                    max: "86400",
                    step: "1",
                    value: "{interval_raw}",
                    disabled: !can_write,
                    oninput: move |event| {
                        let raw = event.value();
                        interval_raw.set(raw.clone());
                        if let Some(v) = parse_secs(&raw).filter(|v| (1.0..=86_400.0).contains(v)) {
                            patch_caption(&mut cx, move |c| c.min_interval_secs = v);
                        }
                    },
                }
                span { class: "text-xs text-gray-500 mt-1 block", {t!("flows-caption-interval-hint")} }
            }
            label { class: "flex items-start gap-2 text-sm text-gray-700 select-none",
                input {
                    class: "h-4 w-4 mt-0.5 accent-signal-600",
                    r#type: "checkbox",
                    checked: initial.crop_best,
                    disabled: !can_write,
                    onchange: move |event| {
                        let next = event.checked();
                        patch_caption(&mut cx, move |c| c.crop_best = next);
                    },
                }
                span {
                    span { class: "block", {t!("flows-caption-crop")} }
                    span { class: "text-xs text-gray-500 block", {t!("flows-caption-crop-hint")} }
                }
            }
        }
    }
}

/// Fusion inspector: window length and description language.
#[component]
pub(super) fn MediaFuseForm(
    mut cx: EditorCx,
    initial: MediaFuseConfig,
    can_write: bool,
) -> Element {
    let mut window_raw = use_signal(|| v_to_string(initial.window_secs));
    let window_now = window_raw();
    let window_invalid = parse_secs(&window_now).is_none_or(|v| !(5.0..=3600.0).contains(&v));
    let current = initial.language.clone();
    let custom = !FUSE_LANGUAGES.contains(&current.as_str());

    rsx! {
        div { class: "space-y-3",
            p { class: "text-xs text-gray-500", {t!("flows-fuse-help")} }
            ProviderField {
                current: initial.provider_id,
                can_write,
                on_pick: move |id| patch_fuse(&mut cx, move |c| c.provider_id = id),
            }
            label { class: "block",
                span { class: FIELD_LABEL, {t!("flows-fuse-window")} }
                input {
                    class: number_class(window_invalid),
                    r#type: "number",
                    min: "5",
                    max: "3600",
                    step: "5",
                    value: "{window_raw}",
                    disabled: !can_write,
                    oninput: move |event| {
                        let raw = event.value();
                        window_raw.set(raw.clone());
                        if let Some(v) = parse_secs(&raw).filter(|v| (5.0..=3600.0).contains(v)) {
                            patch_fuse(&mut cx, move |c| c.window_secs = v);
                        }
                    },
                }
                span { class: "text-xs text-gray-500 mt-1 block", {t!("flows-fuse-window-hint")} }
            }
            label { class: "block",
                span { class: FIELD_LABEL, {t!("flows-fuse-language")} }
                select {
                    class: "w-full px-2 py-1 border border-gray-300 rounded-lg text-sm",
                    disabled: !can_write,
                    onchange: move |event| {
                        let next = event.value();
                        patch_fuse(&mut cx, move |c| c.language = next);
                    },
                    for code in FUSE_LANGUAGES {
                        option {
                            key: "{code}",
                            value: "{code}",
                            selected: code == current,
                            if code.is_empty() {
                                {t!("flows-fuse-language-auto")}
                            } else {
                                "{code}"
                            }
                        }
                    }
                    if custom {
                        option { value: "{current}", selected: true, "{current}" }
                    }
                }
            }
            p { class: "text-xs text-gray-500", {t!("flows-fuse-trust")} }
        }
    }
}

fn patch_llm(cx: &mut EditorCx, f: impl FnOnce(&mut LlmTextConfig) + 'static) {
    patch_selected(cx, move |node: &mut FlowNode| {
        if let FlowNodeKind::LlmText { config } = &mut node.kind {
            f(config);
        }
    });
}

/// `llm_text` inspector (D208): instruction, data path, language, length.
#[component]
pub(super) fn LlmTextForm(mut cx: EditorCx, initial: LlmTextConfig, can_write: bool) -> Element {
    let mut max_raw = use_signal(|| initial.max_chars.to_string());
    let max_now = max_raw();
    let (lo, hi) = LLM_OUTPUT_CHARS;
    let max_invalid = max_now
        .trim()
        .parse::<u32>()
        .map_or(true, |v| !(lo..=hi).contains(&v));
    let current = initial.language.clone();
    let custom = !FUSE_LANGUAGES.contains(&current.as_str());
    rsx! {
        div { class: "space-y-3",
            p { class: "text-xs text-gray-500", {t!("flows-llm-help")} }
            ProviderField {
                current: initial.provider_id,
                can_write,
                on_pick: move |id| patch_llm(&mut cx, move |c| c.provider_id = id),
            }
            SkillField {
                current: initial.skill.clone(),
                can_write,
                on_pick: move |name: String| patch_llm(&mut cx, move |c| c.skill = name),
            }
            PromptField {
                config: PromptSource {
                    prompt: initial.prompt.clone(),
                    prompt_ref: initial.prompt_ref.clone(),
                    params: initial.params.clone(),
                },
                can_write,
                label: t!("flows-llm-prompt").to_string(),
                placeholder: t!("flows-llm-prompt-placeholder").to_string(),
                max: LLM_PROMPT_MAX,
                rows: 6,
                on_change: move |s: PromptSource| {
                    patch_llm(
                        &mut cx,
                        move |c| {
                            c.prompt = s.prompt;
                            c.prompt_ref = s.prompt_ref;
                            c.params = s.params;
                        },
                    )
                },
            }
            label { class: "block",
                span { class: FIELD_LABEL, {t!("flows-llm-data-field")} }
                input {
                    class: "w-full px-2 py-1.5 border border-gray-300 rounded-lg text-sm",
                    r#type: "text",
                    value: "{initial.data_field}",
                    placeholder: "payload",
                    disabled: !can_write,
                    oninput: move |event| {
                        let next = event.value();
                        patch_llm(&mut cx, move |c| c.data_field = next);
                    },
                }
                span { class: "text-xs text-gray-500 mt-1 block", {t!("flows-llm-data-field-hint")} }
            }
            div { class: "grid grid-cols-2 gap-2",
                label { class: "block",
                    span { class: FIELD_LABEL, {t!("flows-fuse-language")} }
                    select {
                        class: "w-full px-2 py-1 border border-gray-300 rounded-lg text-sm",
                        disabled: !can_write,
                        onchange: move |event| {
                            let next = event.value();
                            patch_llm(&mut cx, move |c| c.language = next);
                        },
                        for code in FUSE_LANGUAGES {
                            option {
                                key: "{code}",
                                value: "{code}",
                                selected: code == current,
                                if code.is_empty() {
                                    {t!("flows-fuse-language-auto")}
                                } else {
                                    "{code}"
                                }
                            }
                        }
                        if custom {
                            option { value: "{current}", selected: true, "{current}" }
                        }
                    }
                }
                label { class: "block",
                    span { class: FIELD_LABEL, {t!("flows-llm-max-chars")} }
                    input {
                        class: number_class(max_invalid),
                        r#type: "number",
                        min: "{lo}",
                        max: "{hi}",
                        step: "100",
                        value: "{max_raw}",
                        disabled: !can_write,
                        oninput: move |event| {
                            let raw = event.value();
                            max_raw.set(raw.clone());
                            if let Some(v) = raw.trim().parse::<u32>().ok().filter(|v| (lo..=hi).contains(v))
                            {
                                patch_llm(&mut cx, move |c| c.max_chars = v);
                            }
                        },
                    }
                }
            }
            p { class: "text-xs text-gray-500", {t!("flows-llm-trust")} }
        }
    }
}
