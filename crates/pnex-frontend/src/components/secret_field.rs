//! `SecretField` — the single secret input of every functional form
//! (notification channel, HTTP node, WiFi, LLM provider; security.md D113).
//!
//! Two modes, no templating: type a value (owner/admin, creates or
//! replaces the field's dedicated secret server-side) or pick an existing
//! secret of the org. A defined field shows "set · <name>", never a value.

use dioxus::prelude::*;
use dioxus_i18n::t;
use uuid::Uuid;

use crate::api;
use crate::components::icons;
use crate::components::ui::{BTN_SECONDARY_SM, FIELD_ERROR, INPUT};
use pnex_core::secrets::SECRET_VALUE_MAX;
use pnex_core::{SecretFieldInput, SecretFieldView, SecretSlot};

/// Form-side state of a secret field.
#[derive(Clone, Debug, PartialEq, Default)]
pub enum SecretDraft {
    /// No secret (new consumer).
    #[default]
    Empty,
    /// Reference loaded from the server, unchanged.
    Keep(SecretFieldView),
    /// Another existing secret picked.
    Pick(SecretFieldView),
    /// Value typed in the form.
    Value(String),
}

impl SecretDraft {
    /// Initial draft from a consumer's read model.
    pub fn from_view(view: Option<SecretFieldView>) -> Self {
        view.map(Self::Keep).unwrap_or_default()
    }

    /// Wire input of the field; `None` = no secret set.
    pub fn to_input(&self) -> Option<SecretFieldInput> {
        match self {
            Self::Empty => None,
            Self::Keep(v) | Self::Pick(v) => Some(SecretFieldInput::Pick {
                secret_id: v.secret_id,
            }),
            Self::Value(value) if value.is_empty() => None,
            Self::Value(value) => Some(SecretFieldInput::Value {
                value: value.clone(),
            }),
        }
    }

    /// Draft of a graph slot (the name of a reference is looked up by
    /// [`SecretField`]).
    pub fn from_slot(slot: &SecretSlot) -> Self {
        match slot {
            SecretSlot::Unset => Self::Empty,
            SecretSlot::Ref(id) => Self::Keep(SecretFieldView {
                secret_id: *id,
                name: String::new(),
            }),
            SecretSlot::Value(v) => Self::Value(v.clone()),
        }
    }

    /// Graph slot of the draft.
    pub fn to_slot(&self) -> SecretSlot {
        match self {
            Self::Empty => SecretSlot::Unset,
            Self::Keep(v) | Self::Pick(v) => SecretSlot::Ref(v.secret_id),
            Self::Value(v) => SecretSlot::from(v.clone()),
        }
    }

    /// Wire value of the field: the input, or `null` (unchanged / none).
    pub fn to_json(&self) -> serde_json::Value {
        self.to_input()
            .and_then(|i| serde_json::to_value(i).ok())
            .unwrap_or(serde_json::Value::Null)
    }
}

/// Vault writes (typing a value) are owner/admin only (D117).
pub fn can_manage_secrets() -> bool {
    crate::state::access::can("secrets:write")
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Mode {
    Show,
    Type,
    Pick,
}

const TAB: &str = "px-3 py-1 text-xs rounded-md";
const TAB_ON: &str = "px-3 py-1 text-xs rounded-md bg-white shadow text-gray-900";

/// Several lines, a line break at the very end aside.
fn is_multiline(text: &str) -> bool {
    text.trim_end_matches(['\r', '\n']).contains('\n')
}

/// Secret held by a text file; `None` = empty, too long or not UTF-8. The
/// line break that ends a one-line file (a token) is not part of the secret;
/// a PEM key keeps its own.
fn file_value(bytes: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(bytes).ok()?;
    let value = if is_multiline(text) {
        text
    } else {
        text.trim_end_matches(['\r', '\n'])
    };
    (!value.is_empty() && value.len() <= SECRET_VALUE_MAX).then(|| value.to_string())
}

/// Masked input of a secret value: one line, or several for a private key or
/// a file. One line stays a password input (mobile keyboards do not learn
/// it), which drops line breaks: pasting several lines switches to the
/// multi-line input instead.
#[component]
pub fn SecretValueInput(
    id: String,
    value: String,
    #[props(default)] placeholder: String,
    on_change: EventHandler<String>,
) -> Element {
    let mut wants_lines = use_signal(|| false);
    let mut file_error = use_signal(|| false);
    // Back to one line would drop the line breaks of the value.
    let has_lines = value.contains('\n');
    let several = wants_lines() || has_lines;
    rsx! {
        if several {
            textarea {
                id: "{id}",
                class: "{INPUT} font-mono [-webkit-text-security:disc]",
                rows: "6",
                autocomplete: "off",
                autocapitalize: "off",
                spellcheck: "false",
                placeholder: "{placeholder}",
                value: "{value}",
                oninput: move |e| on_change.call(e.value()),
            }
        } else {
            input {
                id: "{id}",
                class: "{INPUT} font-mono",
                r#type: "password",
                autocomplete: "new-password",
                placeholder: "{placeholder}",
                value: "{value}",
                oninput: move |e| on_change.call(e.value()),
                onpaste: move |e| {
                    let text = e.data_transfer().get_as_text().unwrap_or_default();
                    if is_multiline(&text) {
                        e.prevent_default();
                        on_change.call(text);
                    }
                },
            }
        }
        div { class: "mt-2 flex flex-wrap gap-2",
            button {
                r#type: "button",
                class: BTN_SECONDARY_SM,
                aria_pressed: several,
                disabled: has_lines,
                onclick: move |_| wants_lines.toggle(),
                {t!("secret-value-lines")}
            }
            label { class: "{BTN_SECONDARY_SM} cursor-pointer focus-within:outline-2 focus-within:outline-signal",
                {t!("secret-value-import")}
                input {
                    r#type: "file",
                    class: "sr-only",
                    onchange: move |evt| async move {
                        let Some(file) = evt.files().first().cloned() else {
                            return;
                        };
                        // Size first: a huge file is never read into memory.
                        let read = if file.size() <= SECRET_VALUE_MAX as u64 + 2 {
                            file.read_bytes().await.ok()
                        } else {
                            None
                        };
                        let value = read.and_then(|bytes| file_value(&bytes));
                        file_error.set(value.is_none());
                        if let Some(value) = value {
                            on_change.call(value);
                        }
                    },
                }
            }
        }
        if file_error() {
            p { class: FIELD_ERROR, role: "alert", {t!("secret-value-file-invalid")} }
        }
    }
}

#[component]
pub fn SecretField(
    label: String,
    draft: Signal<SecretDraft>,
    /// Owner/admin: may type or pick (D117). Others only see the state:
    /// binding a secret to a field and its destination is owner/admin
    /// only (R9, SEC-W2).
    can_manage: bool,
    /// Viewer: shows the state, no action.
    #[props(default)]
    read_only: bool,
    /// Only an existing secret may be picked: the consumer stores a secret id, not a value.
    #[props(default)]
    pick_only: bool,
    /// Only a typed value: no org secret to pick (the platform's system mail, D1063).
    #[props(default)]
    type_only: bool,
) -> Element {
    let mut draft = draft;
    let managers_only = !read_only && !can_manage;
    let can_type = can_manage && !pick_only;
    let read_only = read_only || !can_manage;
    // A reference loaded from a graph has no name yet: look it up (re-run
    // on draft changes, network only while a name is missing).
    let lookup = use_resource(move || async move {
        let unnamed = matches!(
            &*draft.read(),
            SecretDraft::Keep(v) | SecretDraft::Pick(v) if v.name.is_empty()
        );
        if !unnamed {
            return Vec::new();
        }
        api::secrets::list_all().await.unwrap_or_default()
    });
    let initial = match &*draft.peek() {
        SecretDraft::Keep(_) | SecretDraft::Pick(_) => Mode::Show,
        _ if can_type => Mode::Type,
        _ => Mode::Pick,
    };
    let mut mode = use_signal(|| initial);
    // Per-instance ids: several secret fields can share a page, so the
    // label/control pair is keyed on a process-wide counter.
    let base_id = use_hook(|| {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        format!("secret-field-{}", NEXT.fetch_add(1, Ordering::Relaxed))
    });
    let label_id = format!("{base_id}-label");
    let control_id = format!("{base_id}-input");
    // A reference set from outside (a save stored the typed value) shows
    // as "set".
    use_effect(move || {
        if matches!(draft(), SecretDraft::Keep(_)) {
            mode.set(Mode::Show);
        }
    });
    let options = use_resource(move || async move {
        if read_only || mode() != Mode::Pick {
            return Vec::new();
        }
        api::secrets::list_all().await.unwrap_or_default()
    });

    let current = draft();
    let shown = match &current {
        SecretDraft::Keep(v) | SecretDraft::Pick(v) if !v.name.is_empty() => Some(v.name.clone()),
        SecretDraft::Keep(v) | SecretDraft::Pick(v) => lookup
            .value()
            .read()
            .as_ref()
            .and_then(|list| list.iter().find(|s| s.id == v.secret_id))
            .map(|s| s.name.clone()),
        _ => None,
    };
    let typed = match &current {
        SecretDraft::Value(v) => v.clone(),
        _ => String::new(),
    };
    let picked: Option<Uuid> = match &current {
        SecretDraft::Keep(v) | SecretDraft::Pick(v) => Some(v.secret_id),
        _ => None,
    };
    let choices: Vec<(Uuid, String)> = options
        .value()
        .read()
        .as_ref()
        .map(|list| list.iter().map(|s| (s.id, s.name.clone())).collect())
        .unwrap_or_default();

    rsx! {
        div { class: "space-y-2",
            label {
                id: "{label_id}",
                r#for: "{control_id}",
                class: "block text-sm font-medium text-gray-700",
                {label}
            }
            if mode() == Mode::Show {
                div {
                    class: "flex items-center gap-2",
                    role: "group",
                    aria_labelledby: "{label_id}",
                    span { class: "inline-flex items-center gap-1 rounded-md bg-green-50 border border-green-200 px-2 py-1 text-xs text-green-800",
                        icons::Key { class: "h-3.5 w-3.5" }
                        {t!("secret-field-set")}
                        if let Some(name) = shown {
                            span { class: "font-mono", "· {name}" }
                        }
                    }
                    if !read_only {
                        button {
                            r#type: "button",
                            class: "px-2 py-1 text-xs border border-gray-300 rounded-lg hover:bg-gray-50",
                            onclick: move |_| mode.set(if can_type { Mode::Type } else { Mode::Pick }),
                            {t!("secret-field-change")}
                        }
                    }
                }
            } else if managers_only {
                span { class: "text-xs text-gray-500", {t!("secret-field-managers-only")} }
            } else if read_only {
                span { class: "text-xs text-gray-500", {t!("secret-field-unset")} }
            } else {
                div { class: "inline-flex rounded-lg bg-gray-100 p-0.5",
                    if can_type {
                        button {
                            r#type: "button",
                            class: if mode() == Mode::Type { TAB_ON } else { TAB },
                            onclick: move |_| mode.set(Mode::Type),
                            {t!("secret-field-type")}
                        }
                    }
                    if !type_only {
                        button {
                            r#type: "button",
                            class: if mode() == Mode::Pick { TAB_ON } else { TAB },
                            onclick: move |_| mode.set(Mode::Pick),
                            {t!("secret-field-pick")}
                        }
                    }
                }
                if mode() == Mode::Type {
                    SecretValueInput {
                        id: control_id.clone(),
                        value: typed,
                        placeholder: t!("secret-field-type-placeholder").to_string(),
                        on_change: move |v| draft.set(SecretDraft::Value(v)),
                    }
                } else {
                    select {
                        id: "{control_id}",
                        class: "{INPUT} w-full",
                        onchange: move |e| {
                            let id = e.value().parse::<Uuid>().ok();
                            let found = id
                                .and_then(|id| {
                                    options
                                        .value()
                                        .read()
                                        .as_ref()
                                        .and_then(|list| list.iter().find(|s| s.id == id).cloned())
                                });
                            draft
                                .set(
                                    match found {
                                        Some(s) => {
                                            SecretDraft::Pick(SecretFieldView {
                                                secret_id: s.id,
                                                name: s.name,
                                            })
                                        }
                                        None => SecretDraft::Empty,
                                    },
                                );
                        },
                        option { value: "", selected: picked.is_none(),
                            {t!("secret-field-pick-placeholder")}
                        }
                        for (id, name) in choices {
                            option { value: "{id}", selected: picked == Some(id), {name} }
                        }
                    }
                }
            }
        }
    }
}

/// [`SecretField`] bound to a secret slot of a flow graph node (lot S5):
/// reports every change of the slot through `on_change`.
#[component]
pub fn SecretSlotField(
    label: String,
    slot: SecretSlot,
    can_manage: bool,
    #[props(default)] read_only: bool,
    on_change: EventHandler<SecretSlot>,
) -> Element {
    let mut draft = use_signal(|| SecretDraft::from_slot(&slot));
    let mut last = use_signal(|| slot.clone());
    // Outside change of the slot (a save turned the typed value into a
    // reference): adopt it without reporting it back.
    use_effect(use_reactive!(|slot| {
        if slot.secret_id().is_some() && *last.peek() != slot {
            last.set(slot.clone());
            draft.set(SecretDraft::from_slot(&slot));
        }
    }));
    use_effect(move || {
        let next = draft().to_slot();
        if *last.peek() != next {
            last.set(next.clone());
            on_change.call(next);
        }
    });
    rsx! {
        SecretField {
            label,
            draft,
            can_manage,
            read_only,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_keeps_its_lines_and_a_token_loses_its_final_break() {
        let key = "-----BEGIN KEY-----\nabc\n-----END KEY-----\n";
        assert_eq!(file_value(key.as_bytes()).as_deref(), Some(key));
        assert_eq!(file_value(b"token\r\n").as_deref(), Some("token"));
    }

    #[test]
    fn an_unusable_file_is_refused() {
        assert_eq!(file_value(b"\n"), None);
        assert_eq!(file_value(&[0xff, 0xfe]), None);
        assert_eq!(file_value(&vec![b'a'; SECRET_VALUE_MAX + 1]), None);
    }
}
