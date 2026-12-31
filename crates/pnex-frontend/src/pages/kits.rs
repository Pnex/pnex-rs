//! Page `/kits` (hub.md §3.8, D1517–D1519): the kits of the hub, one kit before it is
//! installed, and the kits the org installed. The installs read only PNeX: a hub that is
//! off or does not answer leaves them on the page. The catalogue is read tap by tap
//! (D1588), each kit with the state of its signature (D1589).

use std::collections::BTreeMap;

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::kits::{
    KitChangeAction, KitDetail, KitInstall, KitInstallInput, KitSignature, KitSummary,
};

use crate::api;
use crate::app::Route;
use crate::components::badges::date_label;
use crate::components::crud::layout::ListLayout;
use crate::components::crud::states::ListStates;
use crate::components::crud::table::{Column, DataTable, RowKey};
use crate::components::ui::{BTN_PRIMARY, BTN_SECONDARY_SM, FIELD_HELP, FIELD_LABEL, INPUT, PANEL};
use crate::state::access::can;
use crate::state::toasts;

fn maturity(m: &str) -> String {
    match m {
        "verified" => t!("kits-maturity-verified").to_string(),
        "deployed" => t!("kits-maturity-deployed").to_string(),
        _ => t!("kits-maturity-draft").to_string(),
    }
}

/// A value as a person types it: a text without its quotes.
fn typed(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// What a person typed, read as `pnex kit install --set` reads it: JSON, else a text.
fn value_of(text: &str) -> serde_json::Value {
    serde_json::from_str(text).unwrap_or_else(|_| serde_json::Value::String(text.to_string()))
}

/// The badge of a signature: « Signed » or « Wrong signature »; nothing when not signed.
fn signature_badge(s: KitSignature) -> Element {
    match s {
        KitSignature::Verified => rsx! {
            span { class: "ml-2 rounded-md bg-signal-soft px-1.5 py-0.5 text-xs font-medium text-signal-800",
                {t!("kits-signed")}
            }
        },
        KitSignature::Invalid => rsx! {
            span { class: "ml-2 rounded-md bg-red-50 px-1.5 py-0.5 text-xs font-medium text-alarm",
                {t!("kits-signature-invalid")}
            }
        },
        KitSignature::Unsigned => rsx! {},
    }
}

/// `name`: the kit open, else the catalogue and the installs. `tap`: where the catalogue is
/// read, `hub` when empty.
#[component]
pub fn Kits(name: String, tap: String) -> Element {
    let mut reload = use_signal(|| 0u32);
    let on_refresh = move |_| reload.with_mut(|r| *r += 1);
    let tap = if tap.is_empty() {
        "hub".to_string()
    } else {
        tap
    };
    if !name.is_empty() {
        let back = tap.clone();
        return rsx! {
            ListLayout {
                title: name.clone(),
                subtitle: Some(t!("kits-title").to_string()),
                can_write: false,
                on_back: move |_| {
                    navigator()
                        .push(Route::Kits {
                            name: String::new(),
                            tap: back.clone(),
                        });
                },
                on_refresh,
                Detail {
                    key: "{tap}-{name}-{reload}",
                    name: name.clone(),
                    tap: tap.clone(),
                }
            }
        };
    }
    let mut sharing = use_signal(|| false);
    let current = tap.clone();
    let catalogue = use_resource(use_reactive!(|current| async move {
        let _ = reload();
        api::kits::list(&current).await
    }));
    let taps = use_resource(move || async move {
        let _ = reload();
        api::kits::taps().await
    });
    let (taps_state, taps_rows) = match &*taps.read() {
        None => (None, Vec::new()),
        Some(Ok(v)) => (Some(Ok(())), v.clone()),
        Some(Err(e)) => (Some(Err(e.clone())), Vec::new()),
    };
    let readable: Vec<String> = taps_rows
        .iter()
        .filter(|t| t.enabled && t.url.is_some())
        .map(|t| t.name.clone())
        .collect();
    let installs = use_resource(move || async move {
        let _ = reload();
        api::kits::installs().await
    });
    let kits = catalogue.read().clone();
    let state = kits
        .as_ref()
        .map(|r| r.as_ref().map(|_| ()).map_err(Clone::clone));
    let rows = kits.and_then(Result::ok).unwrap_or_default();
    let done = installs.read().clone();
    let done_state = done
        .as_ref()
        .map(|r| r.as_ref().map(|_| ()).map_err(Clone::clone));
    let done_rows = done.and_then(Result::ok).unwrap_or_default();
    let columns = vec![
        Column::new(t!("kits-col-kit").to_string(), |k: &KitSummary| {
            rsx! {
                span { class: "block font-medium text-ink break-words",
                    "{k.name}"
                    {signature_badge(k.signature)}
                }
                span { class: "block text-xs text-slate", "{k.description}" }
            }
        }),
        Column::new(t!("kits-col-version").to_string(), |k: &KitSummary| {
            let m = maturity(&k.maturity);
            rsx! {
                span { class: "block tabular-nums", "{k.version}" }
                span { class: "block text-xs text-slate", "{m}" }
            }
        }),
        Column::new(t!("kits-col-objects").to_string(), |k: &KitSummary| {
            rsx! {
                span { class: "tabular-nums", "{k.object_count}" }
            }
        }),
    ];
    let done_columns = vec![
        Column::new(t!("kits-col-kit").to_string(), |i: &KitInstall| {
            rsx! {
                span { class: "font-medium text-ink break-words", "{i.kit}" }
            }
        }),
        Column::new(t!("kits-col-version").to_string(), |i: &KitInstall| {
            rsx! {
                span { class: "tabular-nums", "{i.version}" }
            }
        }),
        Column::new(t!("kits-col-by").to_string(), |i: &KitInstall| {
            let by = i.installed_by_name.clone().unwrap_or_default();
            rsx! {
                span { "{by}" }
            }
        }),
        Column::new(t!("kits-col-date").to_string(), |i: &KitInstall| {
            let at = date_label(&i.installed_at);
            rsx! {
                span { class: "tabular-nums", "{at}" }
            }
        }),
        Column::new(t!("kits-col-objects").to_string(), |i: &KitInstall| {
            let n = i.objects.len();
            rsx! {
                span { class: "tabular-nums", "{n}" }
            }
        }),
    ];
    rsx! {
        ListLayout {
            title: t!("kits-title").to_string(),
            subtitle: Some(t!("kits-subtitle").to_string()),
            can_write: false,
            on_refresh,
            div { class: "space-y-8",
                if crate::state::ai::configured() && can("manifests:apply") {
                    Describe {}
                }
                div {
                    class: "flex items-center justify-between gap-2",
                    hidden: !can("kits:share"),
                    p { class: FIELD_HELP, {t!("kits-share-lead")} }
                    button {
                        class: BTN_SECONDARY_SM,
                        r#type: "button",
                        "data-testid": "kits-share",
                        onclick: move |_| sharing.set(true),
                        {t!("kits-share")}
                    }
                }
                if sharing() {
                    crate::pages::kit_share::Share { on_close: move |_| sharing.set(false) }
                }
                if readable.len() > 1 {
                    div { class: "max-w-xs",
                        label { class: FIELD_LABEL, r#for: "kits-tap", {t!("kits-tap")} }
                        select {
                            id: "kits-tap",
                            class: INPUT,
                            value: "{tap}",
                            onchange: move |e| {
                                navigator()
                                    .push(Route::Kits {
                                        name: String::new(),
                                        tap: e.value(),
                                    });
                            },
                            for name in readable.iter() {
                                option { key: "{name}", value: "{name}", "{name}" }
                            }
                        }
                        p { class: FIELD_HELP, {t!("kits-tap-help")} }
                    }
                }
                ListStates {
                    state,
                    is_empty: rows.is_empty(),
                    empty_message: t!("kits-empty").to_string(),
                    DataTable {
                        columns,
                        rows,
                        row_key: RowKey::new(|k: &KitSummary| k.name.clone()),
                        on_row_click: move |name: String| {
                            navigator()
                                .push(Route::Kits {
                                    name,
                                    tap: tap.clone(),
                                });
                        },
                    }
                }
                section { class: "space-y-3", "data-testid": "kits-installed",
                    h2 { class: "text-base font-semibold text-ink", {t!("kits-installed-title")} }
                    ListStates {
                        state: done_state,
                        is_empty: done_rows.is_empty(),
                        empty_message: t!("kits-installed-empty").to_string(),
                        DataTable {
                            columns: done_columns,
                            rows: done_rows,
                            row_key: RowKey::new(|i: &KitInstall| i.id.to_string()),
                        }
                    }
                }
                crate::pages::kit_taps::Taps {
                    state: taps_state,
                    rows: taps_rows,
                    on_change: move |_| reload.with_mut(|r| *r += 1),
                }
            }
        }
    }
}

/// « Describe your task » (business-automation.md D1583): the assistant writes the objects
/// and files them in "To validate"; nothing is written before a person accepts.
#[component]
fn Describe() -> Element {
    let mut text = use_signal(String::new);
    let ask = move |_| {
        let task = text().trim().to_string();
        if task.is_empty() {
            return;
        }
        crate::components::assistant::open_with(
            t!("kits-describe-prompt", task : task).to_string(),
        );
        text.set(String::new());
    };
    rsx! {
        section { class: "{PANEL} space-y-3", "data-testid": "kits-describe",
            h2 { class: "text-base font-semibold text-ink", {t!("kits-describe-title")} }
            p { class: FIELD_HELP, {t!("kits-describe-help")} }
            label { class: FIELD_LABEL, r#for: "kits-describe-text", {t!("kits-describe-label")} }
            textarea {
                id: "kits-describe-text",
                class: INPUT,
                rows: 4,
                maxlength: 4000,
                "data-testid": "kits-describe-text",
                placeholder: t!("kits-describe-placeholder"),
                value: "{text}",
                oninput: move |e| text.set(e.value()),
            }
            button {
                class: BTN_PRIMARY,
                r#type: "button",
                disabled: text().trim().is_empty(),
                "data-testid": "kits-describe-ask",
                onclick: ask,
                {t!("kits-describe-ask")}
            }
        }
    }
}

#[component]
fn Detail(name: String, tap: String) -> Element {
    let read = use_resource(use_reactive!(|name, tap| async move {
        api::kits::get(&name, &tap).await
    }));
    let value = read.read().clone();
    let state = value
        .as_ref()
        .map(|r| r.as_ref().map(|_| ()).map_err(Clone::clone));
    rsx! {
        ListStates { state, is_empty: false, empty_message: String::new(),
            if let Some(Ok(kit)) = value {
                Install { kit }
            }
        }
    }
}

#[component]
fn Install(kit: KitDetail) -> Element {
    // An update starts from the choices of the install (D1537).
    let held = kit.update.clone();
    let first = held.as_ref().map(|u| u.binds.clone()).unwrap_or_default();
    let mut binds = use_signal(move || first);
    let mut defaults: BTreeMap<String, String> = kit
        .params
        .iter()
        .map(|p| {
            let text = if p.required {
                String::new()
            } else {
                typed(&p.default)
            };
            (p.name.clone(), text)
        })
        .collect();
    for (k, v) in held.iter().flat_map(|u| u.sets.iter()) {
        defaults.insert(k.clone(), typed(v));
    }
    let mut sets = use_signal(move || defaults);
    let overwritten = held
        .as_ref()
        .map_or(0, |u| u.objects.iter().filter(|o| o.conflict).count());
    let mut busy = use_signal(|| false);
    let s = &kit.summary;
    let packs_fit = kit.packs.iter().all(|p| p.fits);
    let bound = kit
        .slots
        .iter()
        .all(|x| binds.read().get(&x.name).is_some_and(|v| !v.is_empty()));
    let set = kit
        .params
        .iter()
        .filter(|p| p.required)
        .all(|p| sets.read().get(&p.name).is_some_and(|v| !v.is_empty()));
    let allowed = can("kits:install");
    let signed = s.signature != KitSignature::Invalid;
    let ready = allowed && s.fits && packs_fit && bound && set && signed && !busy();
    let (kit_name, commit, tap) = (s.name.clone(), s.commit.clone(), s.tap.clone());
    let install = move |_| {
        let input = KitInstallInput {
            commit: commit.clone(),
            tap: Some(tap.clone()),
            binds: binds.read().clone(),
            sets: sets
                .read()
                .iter()
                // An empty field keeps the default; a required one blocks the button.
                .filter(|(_, v)| !v.is_empty())
                .map(|(k, v)| (k.clone(), value_of(v)))
                .collect(),
        };
        let name = kit_name.clone();
        busy.set(true);
        spawn(async move {
            match api::kits::install(&name, &input).await {
                Ok(_) => {
                    toasts::success("kits-installed-toast");
                    navigator().push(Route::Kits {
                        name: String::new(),
                        tap: String::new(),
                    });
                }
                Err(e) => toasts::error(e),
            }
            busy.set(false);
        });
    };
    let short = s.commit.chars().take(7).collect::<String>();
    let (sig_class, sig_label, sig_help) = match s.signature {
        KitSignature::Verified => (
            "text-signal-800",
            t!("kits-signed"),
            t!("kits-signed-help", tap : s.tap.clone()),
        ),
        KitSignature::Unsigned => ("text-ink", t!("kits-unsigned"), t!("kits-unsigned-help")),
        KitSignature::Invalid => (
            "text-alarm",
            t!("kits-signature-invalid"),
            t!("kits-signature-invalid-help", tap : s.tap.clone()),
        ),
    };
    let unfit = (!s.fits).then(|| t!("kits-unfit", range : s.pnex.clone()).to_string());
    rsx! {
        div { class: "grid gap-6 lg:grid-cols-[minmax(0,3fr)_minmax(0,2fr)]",
            article { class: "{PANEL} p-5 space-y-3 min-w-0",
                p { class: "flex gap-3 text-sm text-slate",
                    span { class: "tabular-nums", "{s.version}" }
                    span { {maturity(&s.maturity)} }
                }
                // The README of a kit is written by its author: shown as text, never as HTML.
                p {
                    class: "text-sm text-ink whitespace-pre-line break-words",
                    "data-testid": "kit-readme",
                    "{kit.readme}"
                }
                p { class: "text-xs text-slate",
                    {t!("kits-hub-commit", tap : s.tap.clone(), commit : short)}
                }
                p { class: "text-sm", "data-testid": "kit-signature",
                    span { class: "block font-medium {sig_class}", "{sig_label}" }
                    span { class: "block text-xs text-slate", "{sig_help}" }
                }
            }
            div { class: "space-y-6 min-w-0",
                section { class: "space-y-2",
                    h2 { class: "text-base font-semibold text-ink", {t!("kits-writes")} }
                    ul { class: "{PANEL} divide-y divide-line text-sm",
                        for o in kit.objects.iter() {
                            li { key: "{o.kind}/{o.name}", class: "px-3 py-2",
                                // The manifest is shown before the install: what the kit writes, in full (SEC-160).
                                details {
                                    summary { class: "flex cursor-pointer justify-between gap-3",
                                        span { class: "text-ink break-words", "{o.name}" }
                                        span { class: "text-slate shrink-0", "{o.kind}" }
                                    }
                                    pre {
                                        class: "mt-2 max-h-80 overflow-auto rounded-md bg-gray-50 p-3 text-xs text-ink",
                                        "data-testid": "kit-object-yaml",
                                        {o.yaml.clone().unwrap_or_default()}
                                    }
                                }
                            }
                        }
                    }
                }
                if !kit.packs.is_empty() || !kit.needs.is_empty() || !kit.connectors.is_empty() {
                    section { class: "space-y-2",
                        h2 { class: "text-base font-semibold text-ink", {t!("kits-reads")} }
                        ul { class: "{PANEL} divide-y divide-line text-sm",
                            for p in kit.packs.iter() {
                                li {
                                    key: "pack-{p.key}",
                                    class: "px-3 py-2 flex justify-between gap-3",
                                    span { class: "text-ink",
                                        {t!("kits-pack", key : p.key.clone(), wanted : p.wanted.clone())}
                                    }
                                    if p.fits {
                                        span { class: "text-slate shrink-0",
                                            {t!("kits-pack-installed", version : p.installed.clone().unwrap_or_default())}
                                        }
                                    } else {
                                        span { class: "text-warn font-medium shrink-0",
                                            {t!("kits-pack-missing")}
                                        }
                                    }
                                }
                            }
                            for n in kit.needs.iter() {
                                li {
                                    key: "secret-{n.secret}",
                                    class: "px-3 py-2 flex justify-between gap-3",
                                    span { class: "text-ink",
                                        {t!("kits-secret", name : n.secret.clone())}
                                    }
                                    if n.present {
                                        span { class: "text-slate shrink-0",
                                            {t!("kits-secret-present")}
                                        }
                                    } else {
                                        span { class: "text-warn font-medium shrink-0",
                                            {t!("kits-secret-missing")}
                                        }
                                    }
                                }
                            }
                            for c in kit.connectors.iter() {
                                li {
                                    key: "connector-{c}",
                                    class: "px-3 py-2 text-ink",
                                    {t!("kits-connector", name : c.clone())}
                                }
                            }
                        }
                    }
                }
                if let Some(u) = held.clone() {
                    Changes { update: u }
                }
                section {
                    class: "{PANEL} p-5 space-y-4",
                    "data-testid": "kit-install",
                    h2 { class: "text-base font-semibold text-ink", {t!("kits-install-title")} }
                    for x in kit.slots.iter() {
                        {
                            let slot = x.name.clone();
                            let held = binds.read().get(&slot).cloned().unwrap_or_default();
                            rsx! {
                                div { key: "slot-{x.name}",
                                    label { r#for: "kit-slot-{x.name}", class: FIELD_LABEL, "{x.name}" }
                                    select {
                                        id: "kit-slot-{x.name}",
                                        class: INPUT,
                                        value: "{held}",
                                        onchange: move |e| {
                                            binds.with_mut(|b| b.insert(slot.clone(), e.value()));
                                        },
                                        option { value: "", {t!("kits-slot-none")} }
                                        for c in x.choices.iter() {
                                            option { key: "{c}", value: "{c}", selected: *c == held, "{c}" }
                                        }
                                    }
                                    p { class: FIELD_HELP, {t!("kits-slot-help", kind : x.kind.clone())} }
                                }
                            }
                        }
                    }
                    for p in kit.params.iter() {
                        {
                            let param = p.name.clone();
                            let text = sets.read().get(&param).cloned().unwrap_or_default();
                            let help = if p.required {
                                t!("kits-param-required")
                            } else {
                                t!("kits-param-help", value : typed(& p.default))
                            };
                            rsx! {
                                div { key: "param-{p.name}",
                                    label { r#for: "kit-param-{p.name}", class: FIELD_LABEL, "{p.name}" }
                                    input {
                                        id: "kit-param-{p.name}",
                                        class: INPUT,
                                        value: "{text}",
                                        oninput: move |e| {
                                            sets.with_mut(|m| m.insert(param.clone(), e.value()));
                                        },
                                    }
                                    p { class: FIELD_HELP, "{help}" }
                                }
                            }
                        }
                    }
                    if let Some(unfit) = unfit {
                        p { class: "text-sm text-warn", "{unfit}" }
                    }
                    if !allowed {
                        p { class: "text-sm text-slate", {t!("kits-readonly")} }
                    }
                    if overwritten > 0 {
                        p { class: "text-sm text-warn",
                            {t!("kits-update-overwrites", count : overwritten)}
                        }
                    }
                    button {
                        class: BTN_PRIMARY,
                        "data-testid": "kit-install-button",
                        disabled: !ready,
                        onclick: install,
                        if held.is_some() {
                            {t!("kits-update")}
                        } else {
                            {t!("kits-install")}
                        }
                    }
                }
            }
        }
    }
}

fn action(a: KitChangeAction) -> String {
    match a {
        KitChangeAction::Create => t!("kits-change-create").to_string(),
        KitChangeAction::Update => t!("kits-change-update").to_string(),
        KitChangeAction::Unchanged => t!("kits-change-unchanged").to_string(),
        KitChangeAction::Left => t!("kits-change-left").to_string(),
    }
}

/// What installing the kit again does to each object, and which ones the org changed since.
#[component]
fn Changes(update: pnex_core::kits::KitUpdate) -> Element {
    let unbound = update.unbound.join(", ");
    rsx! {
        section { class: "space-y-2", "data-testid": "kit-update",
            h2 { class: "text-base font-semibold text-ink",
                {t!("kits-update-title", version : update.installed.clone())}
            }
            if !update.unbound.is_empty() {
                p { class: "text-sm text-slate", {t!("kits-update-unbound", slots : unbound)} }
            }
            if let Some(e) = update.error.clone() {
                p { class: "text-sm text-warn break-words", {t!("kits-update-error", detail : e)} }
            }
            ul { class: "{PANEL} divide-y divide-line text-sm",
                for o in update.objects.iter() {
                    li {
                        key: "{o.kind}/{o.name}",
                        class: "px-3 py-2 space-y-1",
                        div { class: "flex justify-between gap-3",
                            span { class: "text-ink break-words", "{o.name}" }
                            span { class: "text-slate shrink-0", {action(o.action)} }
                        }
                        if o.conflict {
                            p { class: "text-xs text-warn font-medium",
                                {t!("kits-change-conflict")}
                            }
                        }
                        if !o.lines.is_empty() {
                            pre { class: "max-h-60 overflow-auto rounded-md bg-gray-50 p-2 text-xs text-ink",
                                {o.lines.join("\n")}
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_param_is_typed_and_read_back_as_the_cli_does() {
        assert_eq!(typed(&serde_json::json!("pump-1")), "pump-1");
        assert_eq!(typed(&serde_json::json!(10)), "10");
        assert_eq!(value_of("15"), serde_json::json!(15));
        assert_eq!(value_of("true"), serde_json::json!(true));
        assert_eq!(value_of("pump-1"), serde_json::json!("pump-1"));
    }
}
