//! The bell (notifications.md D1067): the member's unread notices in this org, read at
//! once and every 60 s, opened as a list above the sidebar footer.

use std::str::FromStr;
use std::time::Duration;

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::notice::NoticeView;

use crate::api;
use crate::app::Route;
use crate::components::badges::date_label;
use crate::util::sleep;

/// Kinds the app has a text for; any other shows a generic line.
const KINDS: [&str; 6] = [
    "proposal_request",
    "proposal_reminder",
    "proposal_escalated",
    "proposal_expired",
    "outpost_journal_gap",
    "process_late",
];

/// The notice's text, from its kind and its arguments.
fn text(n: &NoticeView) -> String {
    let arg = |k: &str| {
        n.args
            .get(k)
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    let due = n
        .args
        .get("due_at")
        .and_then(serde_json::Value::as_str)
        .map(date_label)
        .unwrap_or_default();
    let count = n
        .args
        .get("count")
        .and_then(serde_json::Value::as_i64)
        .unwrap_or_default();
    if KINDS.contains(&n.kind.as_str()) {
        t!(&format!("notice-{}", n.kind.replace('_', "-")), title : arg("title"), due : due, count : count, state : arg("state"))
            .to_string()
    } else {
        t!("notice-other").to_string()
    }
}

#[component]
pub fn NoticeBell(rail: bool) -> Element {
    let mut open = use_signal(|| false);
    let mut tick = use_signal(|| 0u32);
    use_future(move || async move {
        loop {
            sleep(Duration::from_secs(60)).await;
            tick.with_mut(|n| *n += 1);
        }
    });
    let unread = use_resource(move || {
        let _ = tick();
        api::notices::unread()
    });
    let count = match &*unread.read() {
        Some(Ok(n)) => *n,
        _ => 0,
    };
    let label = t!("notices-title", count : count).to_string();
    rsx! {
        div { class: "relative",
            button {
                class:
                if rail {
                    "relative flex w-full items-center justify-center rounded-md py-2 text-slate hover:bg-surface hover:text-ink"
                } else {
                    "relative flex w-full items-center gap-3 rounded-md px-3 py-2 text-left text-sm text-ink hover:bg-surface"
                },
                r#type: "button",
                title: "{label}",
                aria_label: "{label}",
                aria_expanded: open(),
                "data-testid": "notice-bell",
                onclick: move |_| open.toggle(),
                crate::components::icons::Bell { class: "h-5 w-5 shrink-0" }
                if !rail {
                    span { {t!("notices")} }
                }
                if count > 0 {
                    span { class:
                        if rail {
                            "absolute right-1 top-1 min-w-4 rounded-full bg-signal px-1 text-center font-mono text-xs leading-4 text-white"
                        } else {
                            "ml-auto min-w-5 rounded-full bg-signal px-1.5 text-center font-mono text-xs leading-5 text-white"
                        },
                        if count > 99 {
                            "99+"
                        } else {
                            "{count}"
                        }
                    }
                }
            }
            if open() {
                NoticeList {
                    on_close: move |_| {
                        open.set(false);
                        tick.with_mut(|n| *n += 1);
                    },
                }
            }
        }
    }
}

/// The newest notices, above the bell; a click opens its page and marks it read.
#[component]
fn NoticeList(on_close: EventHandler<()>) -> Element {
    let mut reload = use_signal(|| 0u32);
    let rows = use_resource(move || {
        let _ = reload();
        api::notices::recent(20)
    });
    let navigator = use_navigator();
    let list = match &*rows.read() {
        Some(Ok(p)) => Some(p.results.clone()),
        _ => None,
    };
    let any_unread = list
        .as_ref()
        .is_some_and(|l| l.iter().any(|n| n.read_at.is_none()));
    rsx! {
        // A click outside closes the list.
        div { class: "fixed inset-0 z-40", onclick: move |_| on_close.call(()) }
        div {
            class: "absolute bottom-full left-0 z-50 mb-2 w-80 max-w-[calc(100vw-2rem)] rounded-lg border border-line bg-surface shadow-lg",
            role: "dialog",
            "aria-label": t!("notices"),
            "data-testid": "notice-list",
            onkeydown: move |e: KeyboardEvent| {
                if e.key() == Key::Named(NamedKey::Escape) {
                    on_close.call(());
                }
            },
            div { class: "flex items-center justify-between border-b border-line px-4 py-2.5",
                h2 { class: "text-sm font-semibold text-ink", {t!("notices")} }
                if any_unread {
                    button {
                        class: "text-xs text-signal-700 hover:underline",
                        r#type: "button",
                        onclick: move |_| {
                            spawn(async move {
                                if let Err(e) = api::notices::read(None).await {
                                    crate::state::toasts::error(e);
                                }
                                reload.with_mut(|n| *n += 1);
                            });
                        },
                        {t!("notices-read-all")}
                    }
                }
            }
            match list {
                None => rsx! {
                    p { class: "px-4 py-6 text-center text-sm text-slate", {t!("notices-loading")} }
                },
                Some(l) if l.is_empty() => rsx! {
                    p { class: "px-4 py-6 text-center text-sm text-slate", {t!("notices-empty")} }
                },
                Some(l) => rsx! {
                    ul { class: "max-h-96 overflow-y-auto",
                        for n in l {
                            li { key: "{n.id}", class: "border-b border-ground last:border-0",
                                button {
                                    class: "flex w-full items-start gap-2.5 px-4 py-3 text-left hover:bg-gray-50",
                                    r#type: "button",
                                    onclick: {
                                        let n = n.clone();
                                        move |_| {
                                            let n = n.clone();
                                            spawn(async move {
                                                let _ = api::notices::read(Some(&n.id)).await;
                                            });
                                            if let Some(r) = n.link.as_deref().and_then(|l| Route::from_str(l).ok()) {
                                                navigator.push(r);
                                            }
                                            on_close.call(());
                                        }
                                    },
                                    span {
                                        class:
                                        if n.read_at.is_none() {
                                            "mt-1.5 h-2 w-2 shrink-0 rounded-full bg-signal"
                                        } else {
                                            "mt-1.5 h-2 w-2 shrink-0"
                                        },
                                        "aria-hidden": "true",
                                    }
                                    span { class: "min-w-0 flex-1",
                                        span { class:
                                            if n.read_at.is_none() {
                                                "block text-sm font-medium text-ink wrap-anywhere"
                                            } else {
                                                "block text-sm text-slate wrap-anywhere"
                                            },
                                            {text(&n)}
                                        }
                                        span { class: "block text-xs text-slate", {date_label(&n.created_at)} }
                                    }
                                }
                            }
                        }
                    }
                },
            }
        }
    }
}
