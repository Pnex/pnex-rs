//! Live editor of one page: ProseMirror + Yjs mounted by `doc_editor`,
//! toolbar, "/" palette, presence, Markdown import/export and the versions
//! panel. Viewers get the same page read-only (the server enforces it).

use std::time::Duration;

use dioxus::prelude::*;
use dioxus_i18n::t;
use uuid::Uuid;

use crate::api;
use crate::app::Route;
use crate::components::icons;
use crate::components::ui::BTN_PRIMARY_SM;
use crate::doc_editor::{self, DocState};
use crate::state::toasts;

/// Entries of the "/" menu (doc.js `BLOCK_ITEMS`): (command, label key).
const BLOCKS: &[(&str, &str)] = &[
    ("paragraph", "docs-cmd-paragraph"),
    ("h1", "docs-cmd-h1"),
    ("h2", "docs-cmd-h2"),
    ("h3", "docs-cmd-h3"),
    ("bullet", "docs-cmd-bullet"),
    ("ordered", "docs-cmd-ordered"),
    ("task", "docs-cmd-task"),
    ("table", "docs-cmd-table"),
    ("quote", "docs-cmd-quote"),
    ("callout", "docs-cmd-callout"),
    ("codeblock", "docs-cmd-codeblock"),
    ("rule", "docs-cmd-rule"),
    ("live", "docs-cmd-live"),
];

/// Other texts drawn by doc.js: (label name, key).
const CHROME: &[(&str, &str)] = &[
    ("placeholder", "docs-placeholder"),
    ("basicBlocks", "docs-slash-basic"),
    ("noResults", "docs-slash-empty"),
    ("addBlock", "docs-add-block"),
    ("bold", "docs-cmd-bold"),
    ("italic", "docs-cmd-italic"),
    ("underline", "docs-cmd-underline"),
    ("strike", "docs-cmd-strike"),
    ("highlight", "docs-cmd-highlight"),
    ("code", "docs-cmd-code"),
    ("mentionTitle", "docs-mention-title"),
    ("notFound", "docs-not-found"),
    ("taskDone", "docs-task-done"),
    ("calloutNext", "docs-callout-next"),
    ("callout_note", "docs-callout-note"),
    ("callout_tip", "docs-callout-tip"),
    ("callout_important", "docs-callout-important"),
    ("callout_warning", "docs-callout-warning"),
    ("callout_caution", "docs-callout-caution"),
    ("rowAdd", "docs-table-row-add"),
    ("colAdd", "docs-table-col-add"),
    ("rowDelete", "docs-table-row-delete"),
    ("colDelete", "docs-table-col-delete"),
    ("tableDelete", "docs-table-delete"),
    ("link", "docs-cmd-link"),
    ("comment", "docs-cmd-comment"),
    ("liveRefresh", "live-refresh"),
    ("liveEdit", "live-edit"),
    ("liveUntitled", "live-untitled"),
    ("liveWaiting", "live-waiting"),
    ("liveNoRows", "live-no-rows"),
];

/// Live blocks are computed again after this long (the SQL reuse window).
const LIVE_STALE_MS: u64 = 300_000;

const HEADER_BTN: &str =
    "inline-flex items-center gap-1 rounded-md px-2 py-1 text-sm text-gray-600 hover:bg-gray-100";

/// The panel open on the right; one at a time.
#[derive(Clone, Copy, PartialEq)]
enum Panel {
    Outline,
    Links,
    Comments,
    Versions,
}

/// Objects offered after `[[` or `@`: pages first when nothing is typed.
async fn mention_choices(
    page: Uuid,
    text: String,
    types: &[pnex_core::ontology::api::ObjectTypeView],
) -> Vec<doc_editor::MentionChoice> {
    let query = pnex_core::ontology::api::OntologyQuery {
        type_key: text
            .is_empty()
            .then(|| pnex_core::resources::KIND_DOC.to_string()),
        text: Some(text).filter(|t| !t.is_empty()),
        limit: Some(9),
        ..Default::default()
    };
    let rows = match api::ontology::query(&query).await {
        Ok(r) => r.rows,
        Err(_) => return Vec::new(),
    };
    rows.into_iter()
        .map(|r| r.object)
        .filter(|o| o.native_id != page.to_string())
        .take(8)
        .map(|o| doc_editor::MentionChoice {
            r#type: crate::components::ontology::type_label_of(types, &o.type_key),
            object: o.id,
            kind: o.type_key,
            label: o.title,
        })
        .collect()
}

/// Cited objects looked up one by one, past those the server lists for the page.
const MAX_LOOKUPS: usize = 50;

/// Current title of what the page cites, `None` for what is gone or not readable,
/// so that the text shows renames and lost links.
async fn cited_titles(
    page: Uuid,
    host: &str,
) -> (
    std::collections::HashMap<String, Option<String>>,
    Vec<pnex_core::ontology::api::ObjectRef>,
) {
    let cited = doc_editor::cited(host).await;
    if cited.is_empty() {
        return Default::default();
    }
    let known = api::docs::mentions(page).await.unwrap_or_default();
    let mut titles = std::collections::HashMap::new();
    for o in &known {
        titles.insert(o.id.clone(), Some(o.title.clone()));
        if o.type_key == pnex_core::resources::KIND_DOC {
            titles.insert(o.native_id.clone(), Some(o.title.clone()));
        }
    }
    // The list follows an edit a few seconds later: ask before calling a link lost.
    let missing: Vec<_> = cited
        .into_iter()
        .filter(|c| !titles.contains_key(&c.id))
        .take(MAX_LOOKUPS)
        .collect();
    for c in missing {
        let found = if c.page {
            match c.id.parse() {
                Ok(id) => api::docs::detail(id).await.map(|d| Some(d.title)),
                Err(_) => continue,
            }
        } else {
            // A deleted page leaves its closed object behind: nothing to open.
            api::ontology::object(&c.id).await.map(|o| {
                let gone = o.type_key == pnex_core::resources::KIND_DOC && o.valid_to.is_some();
                (!gone).then_some(o.title)
            })
        };
        match found {
            Ok(title) => {
                titles.insert(c.id, title);
            }
            Err(e) if e.status == Some(404) => {
                titles.insert(c.id, None);
            }
            // Offline or refused for another reason: say nothing.
            Err(_) => {}
        }
    }
    (titles, known)
}

/// Stable cursor color of a user (presence).
fn user_color(id: i64) -> &'static str {
    const PALETTE: [&str; 8] = [
        "#2563eb", "#dc2626", "#16a34a", "#9333ea", "#ea580c", "#0891b2", "#db2777", "#65a30d",
    ];
    PALETTE[id.rem_euclid(PALETTE.len() as i64) as usize]
}

#[component]
pub fn DocEditor(id: Uuid) -> Element {
    let host = format!("pnex-doc-{id}");
    let can_write = crate::state::access::can("docs:write");
    let mut state = use_signal(DocState::default);
    let mut mounted = use_signal(|| Option::<bool>::None);
    let mut title = use_signal(String::new);
    let mut panel = use_signal(|| Option::<Panel>::None);
    let mut mentions = use_signal(Vec::<pnex_core::ontology::api::ObjectRef>::new);
    let mut types = use_signal(|| Option::<Vec<pnex_core::ontology::api::ObjectTypeView>>::None);
    let navigator = use_navigator();
    let mut draft = use_signal(|| Option::<doc_editor::SelectionAnchor>::None);
    let mut link_href = use_signal(|| Option::<String>::None);
    let mut notice = use_signal(|| Option::<String>::None);
    let mut live_edit = use_signal(|| Option::<pnex_core::pages::LiveBlock>::None);
    let mut live_refresh = use_signal(Vec::<String>::new);
    // Resolved here (render scope), never inside the mount task.
    let labels = use_hook(|| {
        let map = BLOCKS
            .iter()
            .chain(CHROME)
            .map(|(name, key)| (name.to_string(), t!(key).to_string().into()))
            .collect();
        serde_json::Value::Object(map)
    });

    let mut saved = use_signal(|| (String::new(), String::new()));
    let detail = use_resource(move || async move { api::docs::detail(id).await });
    use_effect(move || {
        if let Some(Ok(d)) = &*detail.read() {
            title.set(d.title.clone());
            saved.set((d.title.clone(), d.revision.clone()));
        }
    });

    // Mount, then poll the JS state; a disconnect asks for a new ticket.
    let host_poll = host.clone();
    use_future(move || {
        let host = host_poll.clone();
        let labels = labels.clone();
        async move {
            let (uid, name) = match crate::state::session::user() {
                Some(u) => (u.id, u.full_name.clone().unwrap_or(u.username.clone())),
                None => (0, String::new()),
            };
            let color = user_color(uid);
            let store = doc_editor::store_key(uid, id);
            let Some(url) = api::docs::live_ws_url(id).await else {
                mounted.set(Some(false));
                return;
            };
            let ok = doc_editor::mount(&host, &url, can_write, &name, color, &labels, &store).await;
            mounted.set(Some(ok));
            if !ok {
                return;
            }
            // Reconnection: a ticket per attempt, exponential backoff
            // (0.5 s → 30 s), reset once synced; a failed ticket fetch is
            // retried, never given up.
            let mut served = 0u64;
            let mut failures = 0u32;
            let mut clock_ms = 0u64;
            let mut next_try_ms = 0u64;
            let mut resolved = false;
            loop {
                crate::util::sleep(Duration::from_millis(300)).await;
                clock_ms += 300;
                let Some(s) = doc_editor::state(&host).await else {
                    continue;
                };
                if s.status == "synced" {
                    failures = 0;
                    if !resolved {
                        resolved = true;
                        let host = host.clone();
                        spawn(async move {
                            let (titles, known) = cited_titles(id, &host).await;
                            doc_editor::set_mention_titles(&host, &titles).await;
                            mentions.set(known);
                        });
                    }
                }
                if s.need_ticket > served && clock_ms >= next_try_ms {
                    if let Some(url) = api::docs::live_ws_url(id).await {
                        doc_editor::reconnect(&host, &url).await;
                        served = s.need_ticket;
                    }
                    failures += 1;
                    next_try_ms = clock_ms + (500u64 << failures.min(6)).min(30_000);
                }
                let clicked = s.active_comment.as_ref().map(|a| a.seq);
                if clicked.is_some()
                    && clicked != state.peek().active_comment.as_ref().map(|a| a.seq)
                {
                    panel.set(Some(Panel::Comments));
                }
                let search = s.mention_query.clone();
                if search != state.peek().mention_query {
                    if let Some(q) = search {
                        let host = host.clone();
                        spawn(async move {
                            if types.peek().is_none() {
                                types.set(api::ontology::types().await.ok());
                            }
                            let known = types.peek().clone().unwrap_or_default();
                            let list = mention_choices(id, q.text, &known).await;
                            doc_editor::set_mention_results(&host, q.seq, &list).await;
                        });
                    }
                }
                // Link / comment asked from the selection bubble.
                let asked = s.request.clone();
                if asked.as_ref().map(|r| r.seq) != state.peek().request.as_ref().map(|r| r.seq) {
                    match asked.as_ref().map(|r| r.kind.as_str()) {
                        Some("link") => link_href.set(Some(String::new())),
                        Some("live-edit") => {
                            let bid = asked.as_ref().and_then(|r| r.bid.clone());
                            // A block just inserted may not be reported yet.
                            let block = s
                                .blocks
                                .iter()
                                .find(|b| Some(&b.bid) == bid.as_ref())
                                .cloned()
                                .or_else(|| {
                                    bid.map(|bid| pnex_core::pages::LiveBlock {
                                        bid,
                                        source: "sql".into(),
                                        ..Default::default()
                                    })
                                });
                            live_edit.set(block);
                        }
                        Some("live-refresh") => {
                            if let Some(bid) = asked.as_ref().and_then(|r| r.bid.clone()) {
                                live_refresh.write().push(bid);
                            }
                        }
                        Some("comment") => {
                            if let Some(a) = doc_editor::selection_anchor(&host).await {
                                draft.set(Some(a));
                                panel.set(Some(Panel::Comments));
                            }
                        }
                        Some("open-mention") => {
                            let object = asked.as_ref().and_then(|r| r.bid.clone());
                            if let Some(object) = object {
                                let known =
                                    mentions.peek().iter().find(|o| o.id == object).cloned();
                                let target = match known {
                                    Some(o) => Some(o),
                                    // Mentioned since the page was opened.
                                    None => api::ontology::object(&object).await.ok().map(|o| {
                                        pnex_core::ontology::api::ObjectRef {
                                            id: o.id,
                                            type_key: o.type_key,
                                            title: o.title,
                                            native_id: o.native_id,
                                        }
                                    }),
                                };
                                match target {
                                    Some(o) => {
                                        navigator.push(super::links::route_of(&o));
                                    }
                                    None => notice.set(Some(t!("docs-mention-gone").to_string())),
                                }
                            }
                        }
                        _ => {}
                    }
                }
                if *state.peek() != s {
                    state.set(s);
                }
            }
        }
    });
    // Live blocks (D831): computed one after the other with the reader's
    // rights, again when their settings change, on "Refresh", or once stale.
    let host_live = host.clone();
    use_future(move || {
        let host = host_live.clone();
        async move {
            let mut computed: std::collections::HashMap<
                String,
                (pnex_core::pages::LiveBlock, u64),
            > = Default::default();
            let mut types = None;
            let mut clock_ms = 0u64;
            loop {
                crate::util::sleep(Duration::from_millis(400)).await;
                clock_ms += 400;
                let blocks = state.peek().blocks.clone();
                let forced: Vec<String> = live_refresh.write().drain(..).collect();
                for b in blocks {
                    let force = forced.contains(&b.bid);
                    let fresh = computed.get(&b.bid).is_some_and(|(seen, at)| {
                        *seen == b && clock_ms.saturating_sub(*at) < LIVE_STALE_MS
                    });
                    if fresh && !force {
                        continue;
                    }
                    if b.source == "objects" && types.is_none() {
                        types = api::ontology::types().await.ok();
                    }
                    doc_editor::set_live_result(&host, &b.bid, &super::live::loading()).await;
                    let r =
                        super::live::compute(&b, force, types.as_deref().unwrap_or_default()).await;
                    doc_editor::set_live_result(&host, &b.bid, &r).await;
                    computed.insert(b.bid.clone(), (b, clock_ms));
                }
            }
        }
    });
    let host_drop = host.clone();
    use_drop(move || doc_editor::unmount(&host_drop));

    let run = {
        let host = host.clone();
        move |name: &'static str| {
            let host = host.clone();
            spawn(async move {
                doc_editor::command(&host, name).await;
            });
        }
    };

    let s = state();
    let status_label = match s.status.as_str() {
        "synced" if s.pending => t!("docs-status-saving"),
        "synced" => t!("docs-status-synced"),
        "offline" => t!("docs-status-offline"),
        "refused" => t!("docs-status-refused"),
        "closed" => t!("docs-status-closed"),
        "toolarge" => t!("docs-status-toolarge"),
        _ => t!("docs-status-connecting"),
    };
    let status_dot = match s.status.as_str() {
        "synced" if !s.pending => "bg-green-500",
        "synced" | "offline" | "connecting" => "bg-amber-400",
        _ => "bg-red-500",
    };

    let mut toggle = move |p: Panel| {
        let open = *panel.peek() == Some(p);
        panel.set((!open).then_some(p));
    };
    let close_panel = move |_| panel.set(None);

    rsx! {
        // The page fills the screen (main has no height of its own); the
        // mobile bar of the shell is 3.5rem tall below lg.
        div { class: "flex min-h-[calc(100dvh-3.5rem)] flex-col bg-white lg:min-h-dvh",
            div { class: "flex flex-wrap items-center gap-1 px-3 py-2 text-sm text-gray-600",
                Link {
                    to: Route::Docs { id: String::new() },
                    class: "{HEADER_BTN}",
                    aria_label: t!("docs-back"),
                    icons::ArrowLeft { class: "h-4 w-4" }
                }
                span { class: "min-w-0 truncate px-1 text-gray-800", {title()} }
                div { class: "ml-auto flex flex-wrap items-center gap-1",
                    span { class: "flex items-center gap-1.5 px-2",
                        span { class: "inline-block h-2 w-2 rounded-full {status_dot}" }
                        {status_label}
                    }
                    if s.peers > 0 {
                        span { class: "px-2", {t!("docs-peers", count : s.peers)} }
                    }
                    if !can_write {
                        span { class: "rounded-md bg-gray-100 px-2 py-0.5 text-xs",
                            {t!("docs-read-only")}
                        }
                    }
                    if can_write {
                        button {
                            class: HEADER_BTN,
                            title: t!("docs-cmd-undo"),
                            aria_label: t!("docs-cmd-undo"),
                            onclick: {
                                let run = run.clone();
                                move |_| run("undo")
                            },
                            icons::Undo { class: "h-4 w-4" }
                        }
                        button {
                            class: HEADER_BTN,
                            title: t!("docs-cmd-redo"),
                            aria_label: t!("docs-cmd-redo"),
                            onclick: {
                                let run = run.clone();
                                move |_| run("redo")
                            },
                            icons::Redo { class: "h-4 w-4" }
                        }
                    }
                    MarkdownActions {
                        host: host.clone(),
                        title: title(),
                        can_write,
                        notice,
                    }
                    button {
                        class: HEADER_BTN,
                        onclick: move |_| toggle(Panel::Outline),
                        icons::List { class: "h-4 w-4" }
                        {t!("docs-outline")}
                    }
                    button {
                        class: HEADER_BTN,
                        onclick: move |_| toggle(Panel::Links),
                        icons::Link { class: "h-4 w-4" }
                        {t!("docs-links")}
                    }
                    button {
                        class: HEADER_BTN,
                        onclick: move |_| toggle(Panel::Comments),
                        icons::MessageCircle { class: "h-4 w-4" }
                        {t!("docs-comments")}
                    }
                    button {
                        class: HEADER_BTN,
                        onclick: move |_| toggle(Panel::Versions),
                        icons::History { class: "h-4 w-4" }
                        {t!("docs-versions")}
                    }
                }
            }
            div { class: "flex flex-1 gap-4",
                div { class: "min-w-0 flex-1 px-6 pb-24 pt-8 md:px-24 md:pt-16",
                    div { class: "mx-auto w-full max-w-[900px]",
                        if let Some(msg) = notice() {
                            div { class: "mb-3 rounded-lg border border-amber-200 bg-amber-50 p-3 text-sm text-amber-800",
                                {msg}
                            }
                        }
                        if let Some(href) = link_href() {
                            LinkBar { host: host.clone(), href, link_href }
                        }
                        TitleField {
                            id,
                            title,
                            saved,
                            can_write,
                        }
                        if mounted() == Some(false) {
                            div { class: "rounded-lg border border-red-200 bg-red-50 p-4 text-sm text-red-700",
                                {t!("docs-editor-unavailable")}
                            }
                        }
                        div { id: "{host}", class: "relative mt-4" }
                    }
                }
                match panel() {
                    Some(Panel::Outline) => rsx! {
                        super::outline::OutlinePanel { host: host.clone(), headings: s.headings.clone(), on_close: close_panel }
                    },
                    Some(Panel::Links) => rsx! {
                        super::links::LinksPanel { id, can_write, on_close: close_panel }
                    },
                    Some(Panel::Comments) => rsx! {
                        super::comments::CommentsPanel {
                            id,
                            host: host.clone(),
                            can_write,
                            comments_seq: s.comments_seq,
                            active: s.active_comment.as_ref().map(|a| a.id),
                            draft,
                            on_close: close_panel,
                        }
                    },
                    Some(Panel::Versions) => rsx! {
                        super::versions::VersionsPanel {
                            id,
                            host: host.clone(),
                            can_write,
                            on_close: close_panel,
                        }
                    },
                    None => rsx! {},
                }
            }
            if let Some(block) = live_edit() {
                super::live::LiveBlockDialog {
                    key: "{block.bid}",
                    host: host.clone(),
                    block,
                    on_close: move |_| live_edit.set(None),
                }
            }
        }
    }
}

/// Inline title, renamed on blur / Enter (writers only).
#[component]
fn TitleField(
    id: Uuid,
    title: Signal<String>,
    /// Title and revision the server holds.
    saved: Signal<(String, String)>,
    can_write: bool,
) -> Element {
    let mut error = use_signal(|| false);
    let mut save = move || {
        let name = title().trim().to_string();
        if name.is_empty() {
            error.set(true);
            return;
        }
        let (held, revision) = saved.peek().clone();
        // Enter then blur asks twice for the same title.
        if name == held {
            return;
        }
        saved.set((name.clone(), revision.clone()));
        spawn(async move {
            match api::docs::rename(id, &revision, name).await {
                Ok(d) => {
                    saved.set((d.title, d.revision));
                    error.set(false);
                }
                Err(e) => {
                    saved.set((held, revision));
                    error.set(true);
                    toasts::error(e);
                }
            }
        });
    };
    if !can_write {
        return rsx! {
            h1 { class: "break-words text-4xl font-bold text-gray-900", {title()} }
        };
    }
    rsx! {
        input {
            class: "w-full bg-transparent text-4xl font-bold text-gray-900 outline-none placeholder:text-gray-300",
            class: if error() { "rounded-md ring-1 ring-red-400" },
            aria_label: t!("docs-field-title"),
            placeholder: t!("docs-field-title"),
            value: "{title}",
            oninput: move |e| title.set(e.value()),
            onblur: move |_| save(),
            onkeydown: move |e| {
                if e.key() == Key::Named(NamedKey::Enter) {
                    save();
                }
            },
        }
    }
}

/// Link input for the selection; refused schemes stay in the bar.
#[component]
fn LinkBar(host: String, href: String, link_href: Signal<Option<String>>) -> Element {
    let mut refused = use_signal(|| false);
    let apply = move |_| {
        let host = host.clone();
        let href = link_href().unwrap_or_default();
        spawn(async move {
            if doc_editor::link(&host, &href).await {
                link_href.set(None);
            } else {
                refused.set(true);
            }
        });
    };
    rsx! {
        div { class: "mb-2 flex flex-wrap items-center gap-2 rounded-lg border border-gray-200 bg-gray-50 p-2",
            input {
                class: "min-w-0 flex-1 rounded-md border border-gray-300 px-2 py-1 text-sm",
                placeholder: "https://",
                aria_label: t!("docs-cmd-link"),
                value: "{href}",
                oninput: move |e| link_href.set(Some(e.value())),
            }
            button { class: BTN_PRIMARY_SM, onclick: apply, {t!("docs-link-apply")} }
            button {
                class: "px-3 py-1 text-sm text-gray-600",
                onclick: move |_| link_href.set(None),
                {t!("docs-cancel")}
            }
            if refused() {
                span { class: "w-full text-xs text-red-600", {t!("docs-link-refused")} }
            }
        }
    }
}

/// Markdown export (download) and import (appended to the page).
#[component]
fn MarkdownActions(
    host: String,
    title: String,
    can_write: bool,
    notice: Signal<Option<String>>,
) -> Element {
    let host_export = host.clone();
    let export = move |_| {
        let host = host_export.clone();
        let file = format!("{}.md", title.trim().replace(['/', '\\'], "-"));
        spawn(async move {
            match doc_editor::export_markdown(&host).await {
                Some(md)
                    if crate::util::trigger_download(&file, "text/markdown", md.as_bytes()) => {}
                _ => notice.set(Some(t!("docs-export-failed").to_string())),
            }
        });
    };
    rsx! {
        button { class: HEADER_BTN, onclick: export,
            icons::Download { class: "h-4 w-4" }
            {t!("docs-export-md")}
        }
        if can_write {
            label { class: "{HEADER_BTN} cursor-pointer",
                icons::Upload { class: "h-4 w-4" }
                {t!("docs-import-md")}
                input {
                    class: "hidden",
                    r#type: "file",
                    accept: ".md,.markdown,text/markdown,text/plain",
                    onchange: move |evt| {
                        let host = host.clone();
                        async move {
                            let Some(file) = evt.files().first().cloned() else {
                                return;
                            };
                            let text = file.read_string().await.unwrap_or_default();
                            if !doc_editor::import_markdown(&host, &text).await {
                                notice.set(Some(t!("docs-import-failed").to_string()));
                            }
                        }
                    },
                }
            }
        }
    }
}
