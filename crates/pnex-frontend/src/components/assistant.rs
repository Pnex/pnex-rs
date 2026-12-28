//! AI assistant panel — global floating button (every page, authenticated
//! mode) + chat drawer. The tool trace is collapsible; an "Open in the
//! editor" card appears when a tool touched a flow (deep-link via the
//! `?id=` of `/flows`).
//!
//! Conversations (D145): private to the user within the current org,
//! stored by the server. The drawer lists them (new, resume, rename,
//! delete, delete all, export); only the new message is sent, the server
//! rebuilds the history.
//!
//! Mounted in `pages/shell.rs` (Authenticated branch), next to the
//! ToastContainer. Invisible as long as the status is not hydrated or the
//! assistant is disabled/not configured (env kill-switch).

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::ai_instructions::InstructionKind;
use pnex_core::{AiConversation, AiMessage, AiPageContext, AiSendMessage, AiToolTrace};
use uuid::Uuid;

use crate::api;
use crate::components::instruction_picker::{
    use_active_params, use_instructions, values_given, InstructionOptions, ParamValues,
};
use crate::components::side_drawer::SideDrawer;
use crate::components::ui::{BTN_PRIMARY_SM, BTN_SECONDARY_SM, INPUT};
use crate::state::{ai, toasts};

/// Conversation shown by the drawer, kept across open/close (reset when
/// the org changes: a conversation belongs to one org).
static CURRENT: GlobalSignal<Option<Uuid>> = Signal::global(|| None);
/// Bubbles of the conversation in `LOADED`, kept while the drawer is closed
/// so a pending turn and its answer survive closing it.
static MESSAGES: GlobalSignal<Vec<ChatBubble>> = Signal::global(Vec::new);
/// Conversation whose messages are already in `MESSAGES`. A send that
/// creates the conversation marks it loaded before publishing the id:
/// refetching it then would replace the bubble just shown by the server's
/// history (still without the pending message).
static LOADED: GlobalSignal<Option<Uuid>> = Signal::global(|| None);
/// A turn is in flight (one at a time: the server holds a lease per turn).
static SENDING: GlobalSignal<bool> = Signal::global(|| false);
/// Conversation of the turn in flight (`None` while it is being created).
static SENDING_IN: GlobalSignal<Option<Uuid>> = Signal::global(|| None);

#[derive(Clone, Debug, PartialEq)]
enum ChatBubble {
    User(String),
    Assistant {
        text: String,
        trace: Vec<AiToolTrace>,
    },
}

fn bubbles_of(messages: Vec<AiMessage>) -> Vec<ChatBubble> {
    messages
        .into_iter()
        .map(|m| {
            if m.role == pnex_core::AiRole::User {
                ChatBubble::User(m.content)
            } else {
                ChatBubble::Assistant {
                    text: m.content,
                    trace: m.tool_trace,
                }
            }
        })
        .collect()
}

/// Assistant drawer visibility, opened from the sidebar footer entry.
static OPEN: GlobalSignal<bool> = GlobalSignal::new(|| false);
/// Message being typed, kept when Escape or the cross closes the drawer.
static DRAFT: GlobalSignal<String> = Signal::global(String::new);
/// Instant the next new conversation is frozen at (D902).
static FROZEN_NEXT: GlobalSignal<Option<String>> = Signal::global(|| None);
/// Instant of the conversation shown, when it is frozen.
static FROZEN_SHOWN: GlobalSignal<Option<String>> = Signal::global(|| None);

/// Opens the assistant drawer (sidebar footer entry).
pub fn open() {
    *OPEN.write() = true;
}

/// Opens a new conversation with `text` typed in, for the person to read and send.
pub fn open_with(text: String) {
    *CURRENT.write() = None;
    *DRAFT.write() = text;
    *OPEN.write() = true;
}

/// Opens a new conversation frozen at `at` (RFC 3339, D902): every tool
/// answers as of that instant, never later.
pub fn open_frozen(at: String) {
    *CURRENT.write() = None;
    *FROZEN_NEXT.write() = Some(at.clone());
    *FROZEN_SHOWN.write() = Some(at);
    *OPEN.write() = true;
}

/// `2026-01-06 10:15 UTC` from an RFC 3339 instant.
fn frozen_label(at: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(at)
        .map(|t| {
            t.with_timezone(&chrono::Utc)
                .format("%Y-%m-%d %H:%M UTC")
                .to_string()
        })
        .unwrap_or_else(|_| at.to_string())
}

/// One assistant turn: creates the conversation if needed, sends `msg`,
/// appends the answer if its conversation is still the one loaded.
async fn run_turn(msg: AiSendMessage) {
    let id = match CURRENT() {
        Some(id) => Ok(id),
        None => {
            let frozen = FROZEN_NEXT.write().take();
            api::ai::create_conversation(frozen).await.map(|c| c.id)
        }
    };
    let result = match id {
        Ok(id) => {
            *LOADED.write() = Some(id);
            *SENDING_IN.write() = Some(id);
            *CURRENT.write() = Some(id);
            api::ai::send_message(id, msg).await.map(|r| (id, r))
        }
        Err(err) => Err(err),
    };
    match result {
        // Shown only if its conversation is still the one loaded; otherwise
        // opening it again reloads the answer from the server.
        Ok((id, resp)) if *LOADED.peek() == Some(id) => {
            MESSAGES.write().push(ChatBubble::Assistant {
                text: resp.answer,
                trace: resp.tool_trace,
            })
        }
        Ok(_) => {}
        Err(err) => toasts::error(err),
    }
    *SENDING.write() = false;
}

#[component]
pub fn AssistantPanel() -> Element {
    // Status hydration: on mount, then on EVERY org change (the AI config
    // is per org — a stale status would wrongly hide/show the panel). The
    // org is read in the effect's reactive scope.
    let mut hydrated_org = use_signal(|| Option::<i64>::None);
    use_effect(move || {
        let org_id = crate::state::org::current();
        if hydrated_org() == org_id {
            return;
        }
        hydrated_org.set(org_id);
        *CURRENT.write() = None;
        DRAFT.write().clear();
        spawn(async move {
            ai::refresh_status().await;
        });
    });

    // Created here, so its task belongs to this always-mounted panel:
    // closing the drawer must not abort a turn in flight.
    let start_turn = use_callback(move |msg: AiSendMessage| {
        spawn(run_turn(msg));
    });

    if !ai::visible() {
        return rsx! {};
    }
    rsx! {
        if OPEN() {
            AssistantDrawer { on_close: move |_| *OPEN.write() = false, start_turn }
        }
    }
}

#[component]
fn AssistantDrawer(on_close: Callback, start_turn: Callback<AiSendMessage>) -> Element {
    let mut input = DRAFT.signal();
    let mut show_list = use_signal(|| false);
    // Prompt and skill of the next message, by name (D1174): each serves one turn.
    let mut prompt = use_signal(String::new);
    let mut skill = use_signal(String::new);
    let mut values = use_signal(serde_json::Map::new);
    let prompts = use_instructions(InstructionKind::Prompt);
    let skills = use_instructions(InstructionKind::Skill);
    let chosen = prompts.iter().find(|p| p.name == prompt()).cloned();
    let params = use_active_params(chosen.clone());
    let ready = chosen.is_none()
        || params
            .as_ref()
            .is_some_and(|p| values_given(p, &values.read()));
    let prompt_id = chosen.and_then(|p| Uuid::parse_str(&p.id).ok());
    let skill_id = skills
        .iter()
        .find(|s| s.name == skill())
        .and_then(|s| Uuid::parse_str(&s.id).ok());
    // Thinking bubble: only in the conversation of the turn in flight.
    let thinking = move || SENDING() && SENDING_IN() == CURRENT();

    // Resume the current conversation when the drawer opens.
    use_effect(move || {
        let Some(id) = CURRENT() else {
            // A conversation left (org change, frozen opening): its bubbles go.
            if LOADED.peek().is_some() {
                MESSAGES.write().clear();
            }
            *LOADED.write() = None;
            return;
        };
        if *LOADED.peek() == Some(id) {
            return;
        }
        *LOADED.write() = Some(id);
        spawn(async move {
            match api::ai::conversation(id).await {
                Ok(detail) => {
                    *FROZEN_SHOWN.write() = detail.conversation.frozen_at.clone();
                    *MESSAGES.write() = bubbles_of(detail.messages);
                }
                Err(_) => *CURRENT.write() = None,
            }
        });
    });

    // `confirm`: index of a held write of the latest answer to run (SEC-71).
    let mut send = move |text: String, confirm: Option<u32>| {
        let trimmed = text.trim().to_string();
        // A confirmation runs a held action: it carries neither prompt nor skill.
        let (prompt_id, skill_id) = match confirm {
            Some(_) => (None, None),
            None => (prompt_id, skill_id),
        };
        if (trimmed.is_empty() && prompt_id.is_none())
            || *SENDING.peek()
            || (confirm.is_none() && !ready)
        {
            return;
        }
        let shown = match prompt_id {
            Some(_) => format!("{}\n{trimmed}", prompt.peek()).trim().to_string(),
            None => trimmed.clone(),
        };
        MESSAGES.write().push(ChatBubble::User(shown));
        let params = match prompt_id {
            Some(_) => values.peek().clone(),
            None => serde_json::Map::new(),
        };
        if confirm.is_none() {
            input.set(String::new());
            prompt.set(String::new());
            skill.set(String::new());
            values.write().clear();
        }
        *SENDING_IN.write() = CURRENT();
        *SENDING.write() = true;
        // Current page path: the server injects its knowledge card (D142).
        let page = AiPageContext {
            page: Some(router().current::<crate::app::Route>().to_string()),
            ..Default::default()
        };
        start_turn.call(AiSendMessage {
            content: trimmed,
            language: Some(crate::i18n::current_tag()),
            page: Some(page),
            confirm,
            skill_id,
            prompt_id,
            params,
        });
    };

    let new_conversation = move |_| {
        *CURRENT.write() = None;
        *FROZEN_NEXT.write() = None;
        *FROZEN_SHOWN.write() = None;
        MESSAGES.write().clear();
        show_list.set(false);
    };
    let bubbles = MESSAGES();
    let last = bubbles.len().saturating_sub(1);

    // Keep the latest message (and the thinking bubble) in view.
    use_effect(move || {
        let _ = MESSAGES.read().len();
        let _ = thinking();
        let _ = dioxus::document::eval(
            "requestAnimationFrame(() => { const el = document.getElementById('pnex-ai-chat'); \
             if (el) el.scrollTop = el.scrollHeight; });",
        );
    });

    rsx! {
        SideDrawer {
            title: t!("ai-title").to_string(),
            on_close: move |_| on_close.call(()),
            div { class: "flex shrink-0 flex-wrap gap-2 border-b border-line px-4 py-2",
                button {
                    class: BTN_SECONDARY_SM,
                    r#type: "button",
                    aria_pressed: show_list(),
                    onclick: move |_| show_list.set(!show_list()),
                    {t!("ai-conversations")}
                }
                button {
                    class: BTN_SECONDARY_SM,
                    r#type: "button",
                    onclick: new_conversation,
                    {t!("ai-new-conversation")}
                }
            }
            if show_list() {
                ConversationList {
                    on_open: move |id: Uuid| {
                        *FROZEN_NEXT.write() = None;
                        *CURRENT.write() = Some(id);
                        show_list.set(false);
                    },
                    on_cleared: move |_| {
                        *CURRENT.write() = None;
                        MESSAGES.write().clear();
                    },
                }
            } else {
                if let Some(at) = FROZEN_SHOWN() {
                    p {
                        class: "shrink-0 border-b border-amber-200 bg-amber-50 px-4 py-2 text-xs text-amber-800",
                        "data-testid": "ai-frozen-banner",
                        {t!("ai-frozen-banner", at : frozen_label(& at))}
                    }
                }
                div {
                    id: "pnex-ai-chat",
                    class: "min-h-0 flex-1 overflow-y-auto px-4 py-3 space-y-3",
                    if !ai::configured() {
                        p { class: "text-sm text-amber-700 bg-amber-50 border border-amber-200 rounded-md px-3 py-2",
                            {t!("ai-not-configured")}
                        }
                    }
                    if bubbles.is_empty() && ai::configured() {
                        p { class: "text-sm text-gray-500", {t!("ai-empty")} }
                    }
                    for (idx, bubble) in bubbles.into_iter().enumerate() {
                        Bubble {
                            key: "{idx}",
                            bubble,
                            latest: idx == last && !thinking(),
                            on_confirm: move |(index, tool): (u32, String)| {
                                send(t!("ai-confirm-message", tool : tool), Some(index));
                            },
                        }
                    }
                    if thinking() {
                        // Pending answer: an assistant bubble with animated dots.
                        div { class: "flex justify-start", role: "status",
                            div { class: "inline-flex items-center gap-2 rounded-lg bg-gray-100 px-3 py-2 text-sm text-gray-600",
                                span { class: "flex gap-1",
                                    span { class: "h-1.5 w-1.5 rounded-full bg-gray-500 pnex-typing-dot" }
                                    span {
                                        class: "h-1.5 w-1.5 rounded-full bg-gray-500 pnex-typing-dot",
                                        style: "animation-delay: 150ms",
                                    }
                                    span {
                                        class: "h-1.5 w-1.5 rounded-full bg-gray-500 pnex-typing-dot",
                                        style: "animation-delay: 300ms",
                                    }
                                }
                                {t!("ai-thinking")}
                            }
                        }
                    }
                }
                footer { class: "shrink-0 border-t border-line px-4 py-3",
                    div { class: "mb-2 grid grid-cols-2 gap-2 empty:hidden",
                        if prompts.iter().any(|p| p.active_number.is_some()) {
                            select {
                                class: "{INPUT} min-w-0",
                                aria_label: t!("flows-llm-prompt").to_string(),
                                "data-testid": "ai-prompt",
                                onchange: move |e| {
                                    values.write().clear();
                                    prompt.set(e.value());
                                },
                                option { value: "", selected: prompt().is_empty(),
                                    {t!("ai-prompt-none")}
                                }
                                InstructionOptions {
                                    list: prompts.clone(),
                                    current: prompt(),
                                    missing: String::new(),
                                }
                            }
                        }
                        if skills.iter().any(|s| s.active_number.is_some()) {
                            select {
                                class: "{INPUT} min-w-0",
                                aria_label: t!("flows-llm-skill").to_string(),
                                "data-testid": "ai-skill",
                                onchange: move |e| skill.set(e.value()),
                                option { value: "", selected: skill().is_empty(),
                                    {t!("ai-skill-none")}
                                }
                                InstructionOptions {
                                    list: skills.clone(),
                                    current: skill(),
                                    missing: String::new(),
                                }
                            }
                        }
                    }
                    if prompt_id.is_some() {
                        div { class: "-mx-1 mb-1 max-h-56 space-y-2 overflow-y-auto p-1",
                            ParamValues {
                                params: params.clone().unwrap_or_default(),
                                values,
                            }
                        }
                    }
                    textarea {
                        class: "{INPUT} w-full",
                        rows: "2",
                        value: "{input}",
                        placeholder: t!("ai-placeholder"),
                        oninput: move |event| input.set(event.value()),
                        onkeydown: move |event: Event<KeyboardData>| {
                            if event.key() == Key::Named(NamedKey::Enter) {
                                event.prevent_default();
                                let text = input();
                                send(text, None);
                            }
                        },
                    }
                    div { class: "flex items-center justify-between gap-2 mt-2",
                        p { class: "text-xs text-gray-500 leading-tight",
                            {t!("ai-provider-notice")}
                        }
                        button {
                            class: BTN_PRIMARY_SM,
                            disabled: SENDING() || !ready,
                            onclick: move |_| {
                                let text = input();
                                send(text, None);
                            },
                            {t!("ai-send")}
                        }
                    }
                }
            }
        }
    }
}

/// Conversation list of the drawer: resume, rename, delete, delete all,
/// export.
#[component]
fn ConversationList(on_open: Callback<Uuid>, on_cleared: Callback<()>) -> Element {
    let mut version = use_signal(|| 0u32);
    let rows = use_resource(move || {
        let _ = version();
        async move { api::ai::conversations().await }
    });
    let mut renaming = use_signal(|| Option::<(Uuid, String)>::None);
    // Revision of the conversation being renamed.
    let mut renamed_from = use_signal(String::new);
    let mut to_delete = use_signal(|| Option::<Uuid>::None);
    let mut confirm_all = use_signal(|| false);

    let export = move |_| {
        spawn(async move {
            match api::ai::export_conversations().await {
                Ok(json) => {
                    let bytes = serde_json::to_vec_pretty(&json).unwrap_or_default();
                    crate::util::trigger_download(
                        "pnex-assistant-conversations.json",
                        "application/json",
                        &bytes,
                    );
                }
                Err(err) => toasts::error(err),
            }
        });
    };

    let list: Vec<AiConversation> = match &*rows.read() {
        Some(Ok(page)) => page.results.clone(),
        _ => Vec::new(),
    };
    let loading = rows.read().is_none();

    rsx! {
        div { class: "flex-1 overflow-y-auto px-2 py-2 space-y-1",
            if loading {
                p { class: "text-sm text-gray-500 px-2", {t!("ai-thinking")} }
            } else if list.is_empty() {
                p { class: "text-sm text-gray-500 px-2", {t!("ai-no-conversations")} }
            }
            for conv in list {
                ConversationRow {
                    key: "{conv.id}",
                    conv: conv.clone(),
                    editing: renaming().filter(|(id, _)| *id == conv.id).map(|(_, t)| t),
                    on_open,
                    on_edit: {
                        let revision = conv.revision.clone();
                        move |(id, title): (Uuid, String)| {
                            renamed_from.set(revision.clone());
                            renaming.set(Some((id, title)));
                        }
                    },
                    on_edit_input: move |text: String| {
                        renaming
                            .with_mut(|r| {
                                if let Some((_, t)) = r {
                                    *t = text;
                                }
                            })
                    },
                    on_edit_commit: move |_| {
                        let Some((id, title)) = renaming() else {
                            return;
                        };
                        renaming.set(None);
                        let revision = renamed_from();
                        spawn(async move {
                            if let Err(err) = api::ai::rename_conversation(id, &revision, title).await {
                                toasts::error(err);
                            }
                            version += 1;
                        });
                    },
                    on_delete: move |id: Uuid| to_delete.set(Some(id)),
                }
            }
        }
        footer { class: "border-t border-gray-200 p-3 space-y-2",
            p { class: "text-xs text-gray-500 leading-tight", {t!("ai-history-notice")} }
            div { class: "flex justify-between",
                button {
                    class: "text-xs text-gray-600 hover:text-gray-900",
                    onclick: export,
                    {t!("ai-export")}
                }
                button {
                    class: "text-xs text-red-600 hover:text-red-800",
                    onclick: move |_| confirm_all.set(true),
                    {t!("ai-delete-all")}
                }
            }
        }
        if let Some(id) = to_delete() {
            crate::components::confirm::ConfirmDialog {
                title: t!("ai-delete-title"),
                message: t!("ai-delete-message"),
                confirm_label: t!("ai-delete"),
                on_confirm: move |_| {
                    to_delete.set(None);
                    spawn(async move {
                        match api::ai::delete_conversation(id).await {
                            Ok(()) => {
                                if CURRENT() == Some(id) {
                                    on_cleared.call(());
                                }
                            }
                            Err(err) => toasts::error(err),
                        }
                        version += 1;
                    });
                },
                on_cancel: move |_| to_delete.set(None),
            }
        }
        if confirm_all() {
            crate::components::confirm::ConfirmDialog {
                title: t!("ai-delete-all-title"),
                message: t!("ai-delete-all-message"),
                confirm_label: t!("ai-delete-all"),
                on_confirm: move |_| {
                    confirm_all.set(false);
                    spawn(async move {
                        match api::ai::delete_all_conversations().await {
                            Ok(()) => on_cleared.call(()),
                            Err(err) => toasts::error(err),
                        }
                        version += 1;
                    });
                },
                on_cancel: move |_| confirm_all.set(false),
            }
        }
    }
}

#[component]
fn ConversationRow(
    conv: AiConversation,
    editing: Option<String>,
    on_open: Callback<Uuid>,
    on_edit: Callback<(Uuid, String)>,
    on_edit_input: Callback<String>,
    on_edit_commit: Callback<()>,
    on_delete: Callback<Uuid>,
) -> Element {
    let id = conv.id;
    let title = if conv.title.trim().is_empty() {
        t!("ai-untitled")
    } else {
        conv.title.clone()
    };
    let date: String = conv.last_message_at.chars().take(10).collect();
    let current = CURRENT() == Some(id);
    rsx! {
        div { class:
            if current {
                "flex items-center gap-2 rounded-md px-2 py-1.5 bg-signal-50"
            } else {
                "flex items-center gap-2 rounded-md px-2 py-1.5 hover:bg-gray-50"
            },
            if let Some(text) = editing {
                input {
                    class: "flex-1 border border-gray-300 rounded-md px-2 py-1 text-sm",
                    value: "{text}",
                    oninput: move |e| on_edit_input.call(e.value()),
                    onkeydown: move |e: Event<KeyboardData>| {
                        if e.key() == Key::Named(NamedKey::Enter) {
                            on_edit_commit.call(());
                        }
                    },
                    onblur: move |_| on_edit_commit.call(()),
                }
            } else {
                button {
                    class: "flex-1 min-w-0 text-left",
                    onclick: move |_| on_open.call(id),
                    p { class: "text-sm text-gray-900 truncate", {title.clone()} }
                    p { class: "text-xs text-gray-500", {date} }
                }
                button {
                    class: "text-xs text-gray-500 hover:text-gray-700",
                    aria_label: t!("ai-rename"),
                    onclick: move |_| on_edit.call((id, title.clone())),
                    {"✎"}
                }
                button {
                    class: "text-xs text-gray-500 hover:text-red-600",
                    aria_label: t!("ai-delete"),
                    onclick: move |_| on_delete.call(id),
                    {"🗑"}
                }
            }
        }
    }
}

#[component]
fn Bubble(bubble: ChatBubble, latest: bool, on_confirm: EventHandler<(u32, String)>) -> Element {
    let navigator = use_navigator();
    match bubble {
        ChatBubble::User(text) => rsx! {
            div { class: "flex justify-end",
                div { class: "max-w-[80%] rounded-lg bg-signal-600 text-white px-3 py-2 text-sm whitespace-pre-wrap",
                    {text}
                }
            }
        },
        ChatBubble::Assistant { text, trace } => {
            // Entries touching a flow, cloned ('static closures in rsx).
            let flow_entries: Vec<AiToolTrace> = trace
                .iter()
                .filter(|e| e.ok && e.flow_id.is_some())
                .cloned()
                .collect();
            // Action proposals (D183): the user runs them, never the assistant.
            let proposals: Vec<AiToolTrace> = trace
                .iter()
                .filter(|e| {
                    e.ok && matches!(
                        e.name.as_str(),
                        "propose_action" | "propose_occurrence_change" | "propose_site_recipe"
                    )
                })
                .cloned()
                .collect();
            // Writes held for confirmation (only the latest answer's can run).
            let held: Vec<(u32, AiToolTrace)> = trace
                .iter()
                .enumerate()
                .filter(|(_, e)| {
                    e.code.as_deref() == Some(pnex_core::err_codes::AI_CONFIRM_REQUIRED)
                })
                .map(|(i, e)| (i as u32, e.clone()))
                .collect();
            rsx! {
                div { class: "flex justify-start",
                    div { class: "max-w-[90%] space-y-2",
                        if !trace.is_empty() {
                            details { class: "text-xs text-gray-600 border border-gray-200 rounded-md",
                                summary { class: "px-2 py-1 cursor-pointer select-none",
                                    {t!("ai-tool-trace")}
                                }
                                ul { class: "px-2 py-1 space-y-0.5",
                                    for entry in trace.iter() {
                                        li { class: "flex items-start gap-1",
                                            span { class:
                                                if entry.ok {
                                                    "text-green-600"
                                                } else {
                                                    "text-red-600"
                                                },
                                                {if entry.ok { "✓" } else { "✗" }}
                                            }
                                            span { class: "font-mono", {entry.name.clone()} }
                                            span { class: "text-gray-500",
                                                {
                                                    crate::api::error_i18n::localize_tool_summary(
                                                        entry.code.as_deref(),
                                                        entry.summary_key.as_deref(),
                                                        entry.args.as_ref(),
                                                        &entry.summary,
                                                    )
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        if !text.is_empty() {
                            if super::markdown::looks_like_markdown(&text) {
                                div {
                                    class: "ai-md rounded-lg bg-gray-100 text-gray-900 px-3 py-2 text-sm",
                                    dangerous_inner_html: super::markdown::to_html(&text),
                                }
                            } else {
                                div { class: "rounded-lg bg-gray-100 text-gray-900 px-3 py-2 text-sm whitespace-pre-wrap",
                                    {text}
                                }
                            }
                        }
                        if latest {
                            for (index, entry) in held.into_iter() {
                                HeldAction {
                                    key: "{index}",
                                    index,
                                    entry,
                                    on_confirm,
                                }
                            }
                        }
                        for (i, entry) in proposals.into_iter().enumerate() {
                            ProposalButton { key: "{i}", entry }
                        }
                        // Flow card: the tool touched a flow → deep link.
                        for entry in flow_entries {
                            button {
                                key: "{entry.flow_id:?}",
                                class: "px-3 py-1.5 rounded-md border border-signal-600 text-signal-600 text-sm hover:bg-signal-50",
                                onclick: move |_| {
                                    if let Some(flow_id) = entry.flow_id {
                                        navigator
                                            .push(crate::app::Route::Flows {
                                                id: flow_id.to_string(),
                                            });
                                    }
                                },
                                {t!("ai-open-in-editor")}
                            }
                        }
                    }
                }
            }
        }
    }
}

/// A write the assistant held because its turn read outside content: the
/// user reads the exact arguments, then confirms (runs it as is) or
/// cancels (SEC-71).
#[component]
fn HeldAction(index: u32, entry: AiToolTrace, on_confirm: EventHandler<(u32, String)>) -> Element {
    let mut cancelled = use_signal(|| false);
    let arguments = serde_json::to_string_pretty(&entry.arguments).unwrap_or_default();
    let tool = entry.name.clone();
    let found = entry
        .args
        .as_ref()
        .filter(|a| a["rules"].is_array())
        .map(|a| crate::components::proposals_table::found_by(&a["rules"]));
    rsx! {
        div {
            class: "rounded-md border border-amber-300 bg-amber-50 px-3 py-2 text-sm space-y-2",
            "data-testid": "ai-held-action",
            p { class: "font-medium text-amber-900", {t!("ai-confirm-title", tool : tool.clone())} }
            p { class: "text-xs text-amber-800", {t!("ai-confirm-hint")} }
            if let Some(rules) = found {
                p {
                    class: "text-xs font-medium text-amber-900 wrap-anywhere",
                    "data-testid": "ai-held-rules",
                    {t!("proposals-found-by", rules : rules)}
                }
            }
            pre { class: "text-xs bg-white border border-amber-200 rounded-md p-2 overflow-x-auto max-h-48",
                {arguments}
            }
            if cancelled() {
                p { class: "text-xs text-gray-600", {t!("ai-confirm-cancelled")} }
            } else {
                div { class: "flex gap-2",
                    button {
                        class: BTN_PRIMARY_SM,
                        "data-testid": "ai-held-confirm",
                        onclick: move |_| on_confirm.call((index, tool.clone())),
                        {t!("ai-confirm-run")}
                    }
                    button {
                        class: "px-3 py-1.5 rounded-md border border-gray-300 text-gray-700 text-sm hover:bg-gray-50",
                        onclick: move |_| cancelled.set(true),
                        {t!("ai-confirm-cancel")}
                    }
                }
            }
        }
    }
}

/// Button of an assistant action proposal: opens the invocation dialog
/// pre-filled with the proposed parameters.
#[component]
fn ProposalButton(entry: AiToolTrace) -> Element {
    if entry.name == "propose_occurrence_change" {
        return rsx! {
            OccurrenceProposal { entry }
        };
    }
    if entry.name == "propose_site_recipe" {
        return rsx! {
            SiteRecipeProposal { entry }
        };
    }
    let mut open = use_signal(|| false);
    let arg = |k: &str| {
        entry
            .arguments
            .get(k)
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string()
    };
    let (object_id, action) = (arg("object_id"), arg("action"));
    let params = entry
        .arguments
        .get("params")
        .and_then(|v| v.as_object())
        .cloned()
        .unwrap_or_default();
    let label = entry
        .args
        .as_ref()
        .and_then(|a| a.get("action"))
        .and_then(|v| v.as_str())
        .unwrap_or(&action)
        .to_string();
    rsx! {
        button {
            class: "px-3 py-1.5 rounded-md border border-signal-600 text-signal-600 text-sm hover:bg-signal-50",
            "data-testid": "ai-review-action",
            onclick: move |_| open.set(true),
            {t!("ai-review-action", action : label.clone())}
        }
        if open() {
            crate::components::ontology::action_dialog::ActionDialog {
                object_id,
                action_key: action,
                initial: params,
                on_close: move |_| open.set(false),
            }
        }
    }
}

/// Button of an occurrence change proposal: loads the occurrence, then
/// opens the Calendar dialog pre-filled with the proposed change.
#[component]
fn OccurrenceProposal(entry: AiToolTrace) -> Element {
    let mut open = use_signal(|| false);
    let arg = |k: &str| {
        entry
            .arguments
            .get(k)
            .and_then(|v| v.as_str())
            .map(String::from)
    };
    let (id, change, date) = (
        arg("range_id").unwrap_or_default(),
        arg("change"),
        arg("date"),
    );
    let label = entry
        .args
        .as_ref()
        .and_then(|a| a.get("label"))
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();
    let range = use_resource(move || {
        let id = id.clone();
        async move {
            if open() {
                crate::api::time_ranges::get(&id).await.ok()
            } else {
                None
            }
        }
    });
    let loaded = range.read().clone().flatten();
    rsx! {
        button {
            class: "px-3 py-1.5 rounded-md border border-signal-600 text-signal-600 text-sm hover:bg-signal-50",
            "data-testid": "ai-review-occurrence",
            onclick: move |_| open.set(true),
            {
                t!(
                    "ai-review-occurrence", change : change.clone().unwrap_or_default(), label :
                    label.clone()
                )
            }
        }
        if open() {
            if let Some(r) = loaded {
                crate::pages::calendar::OccurrenceDialog {
                    range: r,
                    can_write: crate::state::access::can("ontology:write"),
                    initial_change: change.clone(),
                    initial_date: date.clone(),
                    on_close: move |_| open.set(false),
                    on_done: move |_| open.set(false),
                }
            }
        }
    }
}

/// Button of a proposed navigation rule: opens it in the studio of its
/// site as an unsaved draft; the user plays and saves it (D144).
#[component]
fn SiteRecipeProposal(entry: AiToolTrace) -> Element {
    let navigator = use_navigator();
    let mut error = use_signal(|| None::<String>);
    let arg = |k: &str| {
        entry
            .arguments
            .get(k)
            .and_then(|v| v.as_str())
            .map(str::to_string)
    };
    let (yaml, recipe_id) = (arg("document").unwrap_or_default(), arg("recipe_id"));
    let open = move |_| {
        let (yaml, recipe_id) = (yaml.clone(), recipe_id.clone());
        spawn(async move {
            let recipe = match crate::api::site_recipes::validate(&yaml).await {
                Ok(r) => r,
                Err(e) => {
                    error.set(Some(crate::api::error_i18n::localize(&e)));
                    return;
                }
            };
            let site = pnex_core::site_recipe::site_host(&recipe.site).unwrap_or_default();
            *crate::pages::web_sites::PROPOSED.write() =
                Some(crate::pages::web_sites::ProposedRule {
                    site: site.clone(),
                    recipe,
                    yaml,
                    recipe_id,
                });
            navigator.push(crate::app::Route::WebSiteStudio { site });
        });
    };
    rsx! {
        button {
            class: "px-3 py-1.5 rounded-md border border-signal-600 text-signal-600 text-sm hover:bg-signal-50",
            onclick: open,
            {t!("ai-open-in-studio")}
        }
        if let Some(e) = error() {
            p { class: "text-xs text-red-600", "{e}" }
        }
    }
}
