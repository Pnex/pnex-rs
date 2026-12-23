//! The editor of a notebook: its cells, or its document in YAML or JSON. Both are the
//! same thing (D1346): going from one to the other loses nothing but comments.

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::analysis::AnalysisState;
use pnex_core::datasets::Dataset;
use pnex_core::notebook::document::{
    parse, to_json, to_yaml, violations, Cell, Notebook, NotebookDoc, NotebookViolation,
};

use super::cell::{renamed, Act, CellView};
use super::explorer::{Explorer, Pick};
use super::queries::Queries;
use super::state::{basis, code_of, free_name, with_results, Run, RunState, Slot};
use crate::api;
use crate::api::error_i18n::localize;
use crate::app::Route;
use crate::components::code_editing::{CodeLang, Word};
use crate::components::code_highlight::{FunctionCodeEditor, LineMark, MarkSeverity};
use crate::components::crud::states::ListStates;
use crate::components::editor_shell::{ConflictDialog, EditorShell, EditorStatus, StatusTone};
use crate::components::icons;
use crate::components::ui::{BTN_PRIMARY_SM, BTN_SECONDARY_SM, MODE, MODE_ACTIVE};
use crate::components::versions_drawer::{VersionRow, VersionsDrawer};
use crate::state::access::can;
use crate::state::toasts;

/// How often the page asks for a result.
const POLL: std::time::Duration = std::time::Duration::from_millis(500);

#[derive(Debug, Clone, Copy, PartialEq)]
enum Mode {
    Cells,
    Yaml,
    Json,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Panel {
    Explorer,
    Queries,
    Versions,
}

/// The notebook on screen. Copied in every handler, as its signals are.
#[derive(Clone, Copy, PartialEq)]
struct Desk {
    base: Signal<Option<Notebook>>,
    name: Signal<String>,
    slots: Signal<Vec<Slot>>,
    mode: Signal<Mode>,
    /// The document, while it is edited as text, and as it was when that began.
    text: Signal<String>,
    shown: Signal<String>,
    wrong: Signal<Vec<NotebookViolation>>,
    busy: Signal<bool>,
    saving: Signal<bool>,
    /// A newer version was saved meanwhile: the author reloads or overwrites.
    conflict: Signal<bool>,
    next_uid: Signal<u64>,
}

impl Desk {
    /// The document the cells make.
    fn doc(&self) -> Option<NotebookDoc> {
        let base = self.base.read();
        let base = base.as_ref()?;
        let mut doc = pnex_core::notebook::document::blank(&self.name.read());
        doc.metadata.name = base.key.clone();
        doc.spec.description = base.description.clone();
        doc.spec.cells = self.slots.read().iter().map(|s| s.cell.clone()).collect();
        Some(doc)
    }

    fn open(mut self, n: Notebook) {
        match parse(&n.document) {
            Ok(doc) => {
                self.show(&doc);
                self.mode.set(Mode::Cells);
            }
            // Written before a rule refused it: it opens as text, to be mended.
            Err(v) => {
                self.name.set(n.name.clone());
                self.text.set(n.document.clone());
                self.shown.set(n.document.clone());
                self.wrong.set(v);
                self.mode.set(Mode::Yaml);
            }
        }
        self.base.set(Some(n));
    }

    fn show(mut self, doc: &NotebookDoc) {
        let slots = with_results(doc, &self.slots.peek());
        self.next_uid.set(slots.len() as u64);
        self.slots.set(slots);
        self.name.set(doc.spec.name.clone());
        self.wrong.set(Vec::new());
    }

    /// The document on screen, checked; what is wrong is shown otherwise.
    fn checked(mut self) -> Option<NotebookDoc> {
        let read = if *self.mode.peek() == Mode::Cells {
            let doc = self.doc()?;
            let v = violations(&doc);
            if v.is_empty() {
                Ok(doc)
            } else {
                Err(v)
            }
        } else {
            parse(&self.text.peek())
        };
        match read {
            Ok(doc) => {
                self.wrong.set(Vec::new());
                Some(doc)
            }
            Err(v) => {
                self.wrong.set(v);
                None
            }
        }
    }

    fn switch(mut self, to: Mode) {
        if to == *self.mode.peek() {
            return;
        }
        let Some(doc) = self.checked() else { return };
        self.show(&doc);
        if to != Mode::Cells {
            let saved = self.base.peek().as_ref().map(|b| b.document.clone());
            let saved = saved.unwrap_or_default();
            let json = saved.trim_start().starts_with('{');
            // The saved text as it was written, when nothing changed.
            let text = if json == (to == Mode::Json) && parse(&saved).as_ref() == Ok(&doc) {
                Ok(saved)
            } else if to == Mode::Json {
                to_json(&doc)
            } else {
                to_yaml(&doc)
            };
            let text = text.unwrap_or_default();
            self.shown.set(text.clone());
            self.text.set(text);
        }
        self.mode.set(to);
    }

    fn dirty(&self) -> bool {
        let base = self.base.read();
        let Some(base) = base.as_ref() else {
            return false;
        };
        if *self.mode.read() != Mode::Cells && *self.text.read() != *self.shown.read() {
            return true;
        }
        // A document that does not read has no cells: only its text can change.
        parse(&base.document).is_ok_and(|saved| self.doc().is_some_and(|d| d != saved))
    }

    /// Drops the work on screen for the server's version.
    async fn reload(self) {
        let id = self.base.peek().as_ref().map(|b| b.id.clone());
        let Some(id) = id else { return };
        match api::notebooks::get(&id).await {
            Ok(n) => self.open(n),
            Err(e) => toasts::error(e),
        }
    }

    /// `overwrite`: saves on the server's current version, whatever it holds.
    async fn save(mut self, overwrite: bool) {
        if *self.saving.peek() {
            return;
        }
        let Some(doc) = self.checked() else { return };
        let Some((id, mut version)) = self
            .base
            .peek()
            .as_ref()
            .map(|b| (b.id.clone(), b.current_version_number))
        else {
            return;
        };
        let text = if *self.mode.peek() == Mode::Cells {
            to_yaml(&doc).unwrap_or_default()
        } else {
            self.text.peek().clone()
        };
        self.saving.set(true);
        if overwrite {
            match api::notebooks::get(&id).await {
                Ok(now) => version = now.current_version_number,
                Err(e) => {
                    toasts::error(e);
                    self.saving.set(false);
                    return;
                }
            }
        }
        match api::notebooks::update(&id, version, text.clone()).await {
            Ok(n) => {
                if *self.mode.peek() != Mode::Cells {
                    self.show(&doc);
                    self.shown.set(text);
                }
                self.base.set(Some(n));
                toasts::success("toast-notebook-saved");
            }
            // The work stays on screen: the author chooses what to do with it.
            Err(e) if e.is_version_conflict() => self.conflict.set(true),
            Err(e) => toasts::error(localize(&e)),
        }
        self.saving.set(false);
    }

    fn set_run(mut self, uid: u64, basis: &str, state: RunState) {
        self.slots.with_mut(|all| {
            if let Some(s) = all.iter_mut().find(|s| s.uid == uid) {
                s.run = Some(Run {
                    basis: basis.to_string(),
                    state,
                });
            }
        });
    }

    /// Runs one cell up to its result. `false` when it failed.
    async fn run(self, uid: u64) -> bool {
        let Some(doc) = self.checked() else {
            return false;
        };
        let found = {
            let slots = self.slots.peek();
            let i = slots.iter().position(|s| s.uid == uid);
            i.map(|i| (slots[i].cell.name().to_string(), basis(&slots, i)))
        };
        let Some((name, basis)) = found else {
            return false;
        };
        self.set_run(uid, &basis, RunState::Running);
        let sent = api::notebooks::run(to_yaml(&doc).unwrap_or_default(), name).await;
        let mut run = match sent {
            Ok(run) => run,
            Err(e) => {
                self.set_run(uid, &basis, RunState::Refused(localize(&e)));
                return false;
            }
        };
        while let Some(q) = &run.query {
            if !matches!(q.state, AnalysisState::Queued | AnalysisState::Running) {
                break;
            }
            crate::util::sleep(POLL).await;
            match api::analysis::get(&q.id).await {
                Ok(q) => run.query = Some(q),
                Err(e) => {
                    self.set_run(uid, &basis, RunState::Refused(localize(&e)));
                    return false;
                }
            }
        }
        let failed = |s: AnalysisState| s == AnalysisState::Failed;
        let done = run.error.is_none() && !run.query.as_ref().is_some_and(|q| failed(q.state));
        self.set_run(uid, &basis, RunState::Answered(Box::new(run)));
        done
    }

    /// Runs `uids` in order, one at a time as the server does, up to the first failure.
    fn start(mut self, uids: Vec<u64>) {
        if *self.busy.peek() {
            return;
        }
        self.busy.set(true);
        spawn(async move {
            for uid in uids {
                if !self.run(uid).await {
                    break;
                }
            }
            self.busy.set(false);
        });
    }

    fn add(mut self, at: usize, make: impl FnOnce(String) -> Cell) {
        let uid = *self.next_uid.peek();
        self.next_uid.set(uid + 1);
        self.slots.with_mut(|all| {
            let cell = make(free_name(all));
            let at = at.min(all.len());
            all.insert(
                at,
                Slot {
                    uid,
                    cell,
                    run: None,
                },
            );
        });
    }

    /// Adds a cell that describes the columns of a Table, and runs it.
    fn profile(self, table: &str) {
        let uid = *self.next_uid.peek();
        let code = format!("profile(table({}))", serde_json::Value::from(table));
        self.add(usize::MAX, |name| Cell::Starlark { name, code });
        self.start(vec![uid]);
    }

    fn change(mut self, uid: u64, cell: Cell) {
        self.slots.with_mut(|all| {
            if let Some(s) = all.iter_mut().find(|s| s.uid == uid) {
                s.cell = cell;
            }
        });
    }

    fn act(mut self, uid: u64, act: Act) {
        if act == Act::Run {
            return self.start(vec![uid]);
        }
        self.slots.with_mut(|all| {
            let Some(i) = all.iter().position(|s| s.uid == uid) else {
                return;
            };
            match act {
                Act::Up if i > 0 => all.swap(i, i - 1),
                Act::Down if i + 1 < all.len() => all.swap(i, i + 1),
                Act::Remove => {
                    all.remove(i);
                }
                _ => {}
            }
        });
    }
}

/// A name as the language of the cell writes it.
fn written(pick: &Pick, cell: &Cell) -> Option<String> {
    let quoted = |s: &str| format!("\"{}\"", s.replace('"', "\"\""));
    // A Starlark string reads the escapes of JSON.
    let string = |s: &str| serde_json::Value::from(s).to_string();
    Some(match (cell, pick) {
        (Cell::Sql { .. }, Pick::Table(n) | Pick::Column(n)) => quoted(n),
        (Cell::Sql { .. }, Pick::Objects(t)) => format!("objects.{t}"),
        (Cell::Starlark { .. }, Pick::Table(n)) => format!("table({})", string(n)),
        (Cell::Starlark { .. }, Pick::Column(n)) => format!("col({})", string(n)),
        (Cell::Starlark { .. }, Pick::Objects(t)) => format!("objects({})", string(t)),
        (Cell::Sql { .. }, Pick::Query(q)) => q.clone(),
        (Cell::Starlark { .. }, Pick::Query(q)) => format!("sql({})", string(q)),
        _ => return None,
    })
}

/// What the code of `cell` can complete: the Tables, and the columns of those that
/// `code`, all it runs with, already names.
fn words_of(tables: &Option<Vec<Dataset>>, cell: &Cell, code: &str) -> Vec<Word> {
    let word = |name: &str, pick: Pick, detail: String| {
        Some(Word {
            name: name.to_string(),
            text: written(&pick, cell)?,
            detail,
        })
    };
    let mut out: Vec<Word> = Vec::new();
    for d in tables.iter().flatten() {
        out.extend(word(
            &d.name,
            Pick::Table(d.name.clone()),
            t!("nb-word-table").to_string(),
        ));
        if code.contains(&d.name) {
            for c in &d.columns {
                // Two Tables may share a column.
                if !out.iter().any(|w| w.name == c.name) {
                    let pick = Pick::Column(c.name.clone());
                    out.extend(word(&c.name, pick, c.data_type.to_string()));
                }
            }
        }
    }
    out
}

fn violation_text(v: &NotebookViolation) -> String {
    match (v.token.as_str(), v.line) {
        ("yaml", Some(line)) => t!("nb-wrong-line", line: line),
        ("yaml", None) => t!("nb-wrong-document"),
        ("duplicate", _) => t!("nb-wrong-duplicate", path: v.path.clone()),
        ("invalid", _) => t!("nb-wrong-name", path: v.path.clone()),
        ("required", _) => t!("nb-wrong-required", path: v.path.clone()),
        _ => t!("nb-wrong-other", path: v.path.clone(), rule: v.token.clone()),
    }
    .to_string()
}

#[component]
pub(super) fn NotebookEditor(id: String) -> Element {
    let desk = Desk {
        base: use_signal(|| None),
        name: use_signal(String::new),
        slots: use_signal(Vec::new),
        mode: use_signal(|| Mode::Cells),
        text: use_signal(String::new),
        shown: use_signal(String::new),
        wrong: use_signal(Vec::new),
        busy: use_signal(|| false),
        saving: use_signal(|| false),
        conflict: use_signal(|| false),
        next_uid: use_signal(|| 0),
    };
    let mut panel = use_signal(|| None::<Panel>);
    let mut active = use_signal(|| None::<u64>);
    // Target cell, generation and text of the last name picked in the explorer.
    let mut insert = use_signal(|| None::<(u64, u64, String)>);
    let load_id = id.clone();
    let loaded = use_resource(move || {
        let id = load_id.clone();
        async move { api::notebooks::get(&id).await.map(|n| desk.open(n)) }
    });
    let tables = use_resource(|| async { api::pipelines::tables("").await.unwrap_or_default() });
    let back = move |_| {
        navigator().push(Route::Notebooks { id: String::new() });
    };
    let state = loaded.read().clone();
    if !matches!(state, Some(Ok(()))) {
        return rsx! {
            div { class: "p-6",
                ListStates {
                    state,
                    is_empty: false,
                    empty_message: String::new(),
                }
            }
        };
    }
    let can_write = can("notebooks:write");
    let can_run = can("analysis:run");
    let dirty = desk.dirty();
    let mode = *desk.mode.read();
    let busy = *desk.busy.read();
    let saving = *desk.saving.read();
    let mut conflict = desk.conflict;
    let version = desk.base.read().as_ref().map(|b| b.current_version_number);
    let slots = desk.slots.read().clone();
    let runnable: Vec<u64> = slots
        .iter()
        .filter(|s| code_of(&s.cell).is_some_and(|c| !c.trim().is_empty()))
        .map(|s| s.uid)
        .collect();
    let wrong = desk.wrong.read().clone();
    let target = active().and_then(|uid| slots.iter().find(|s| s.uid == uid));
    let can_insert =
        can_write && mode == Mode::Cells && target.is_some_and(|s| code_of(&s.cell).is_some());
    let mut toggle = move |p: Panel| panel.set(if panel() == Some(p) { None } else { Some(p) });
    let mut desk_name = desk.name;
    let modes = [
        (Mode::Cells, t!("nb-mode-cells").to_string()),
        (Mode::Yaml, "YAML".to_string()),
        (Mode::Json, "JSON".to_string()),
    ];
    let inserted = move |uid: u64| {
        let wanted = insert().filter(|(target, _, _)| *target == uid);
        wanted.map(|(_, n, text)| (n, text))
    };
    let pick = move |pick: Pick| {
        let slots = desk.slots.peek();
        let target = active().and_then(|uid| slots.iter().find(|s| s.uid == uid));
        if let Some((uid, text)) = target.and_then(|s| Some((s.uid, written(&pick, &s.cell)?))) {
            let next = insert.peek().as_ref().map_or(1, |(_, n, _)| n + 1);
            insert.set(Some((uid, next, text)));
        }
    };
    let reopen = move |text: String| {
        panel.set(None);
        let Desk {
            mut mode,
            mut wrong,
            ..
        } = desk;
        match parse(&text) {
            Ok(doc) => {
                desk.show(&doc);
                mode.set(Mode::Cells);
            }
            Err(v) => wrong.set(v),
        }
    };
    let status = if dirty {
        EditorStatus::new(StatusTone::Amber, t!("functions-dirty").to_string())
    } else {
        EditorStatus::new(StatusTone::Slate, t!("eshell-status-saved").to_string())
    };
    let last = slots.len().saturating_sub(1);
    let all = slots.clone();
    rsx! {
        EditorShell {
            on_back: back,
            title: desk.name.read().clone(),
            on_rename: (can_write && mode == Mode::Cells)
                .then(|| Callback::new(move |v: String| desk_name.set(v))),
            status,
            version: version.map(i64::from),
            banner: rsx! {
                if !wrong.is_empty() {
                    ul {
                        class: "space-y-1 rounded-md border border-red-200 bg-red-50 px-3 py-2 text-sm text-red-800",
                        role: "alert",
                        for (i, v) in wrong.iter().enumerate() {
                            li { key: "{i}", {violation_text(v)} }
                        }
                    }
                }
            },
            actions: rsx! {
                div { class: "inline-flex rounded-md border border-line", role: "group",
                    for (m, label) in modes {
                        button {
                            key: "{label}",
                            class: if m == mode { MODE_ACTIVE } else { MODE },
                            r#type: "button",
                            aria_pressed: m == mode,
                            onclick: move |_| desk.switch(m),
                            "{label}"
                        }
                    }
                }
                button {
                    class: BTN_SECONDARY_SM,
                    aria_pressed: panel() == Some(Panel::Explorer),
                    onclick: move |_| toggle(Panel::Explorer),
                    icons::Database { class: "h-4 w-4" }
                    {t!("nb-explorer")}
                }
                if can_run && mode == Mode::Cells {
                    button {
                        class: BTN_SECONDARY_SM,
                        aria_pressed: panel() == Some(Panel::Queries),
                        onclick: move |_| toggle(Panel::Queries),
                        icons::List { class: "h-4 w-4" }
                        {t!("nb-queries")}
                    }
                }
                button {
                    class: BTN_SECONDARY_SM,
                    aria_pressed: panel() == Some(Panel::Versions),
                    onclick: move |_| toggle(Panel::Versions),
                    icons::History { class: "h-4 w-4" }
                    {t!("functions-history")}
                }
                if can_run && mode == Mode::Cells {
                    button {
                        class: BTN_SECONDARY_SM,
                        disabled: busy || runnable.is_empty(),
                        onclick: move |_| desk.start(runnable.clone()),
                        icons::Play { class: "h-4 w-4" }
                        {t!("nb-run-all")}
                    }
                }
                if can_write {
                    button {
                        class: BTN_PRIMARY_SM,
                        disabled: !dirty || saving,
                        onclick: move |_| desk.save(false),
                        icons::Save { class: "h-4 w-4" }
                        {t!("common-save")}
                    }
                }
            },
            canvas: rsx! {
                if mode == Mode::Cells {
                    div { class: "h-full overflow-y-auto bg-gray-50",
                        div { class: "mx-auto max-w-5xl px-3 py-4 sm:px-6",
                            if slots.is_empty() {
                                p { class: "py-10 text-center text-sm text-slate", {t!("nb-no-cell")} }
                            }
                            for (i, slot) in slots.into_iter().enumerate() {
                                div { key: "{slot.uid}",
                                    if can_write {
                                        AddCell {
                                            quiet: true,
                                            on_add: move |make| desk.add(i, make),
                                        }
                                    }
                                    CellView {
                                        stale: slot.run.as_ref().is_some_and(|r| r.basis != basis(&all, i)),
                                        first: i == 0,
                                        last: i == last,
                                        can_write,
                                        can_run,
                                        busy,
                                        insert: inserted(slot.uid),
                                        words:
                                        if active() == Some(slot.uid) {
                                            words_of(&tables.read(), &slot.cell, &basis(&all, i))
                                        } else {
                                            Vec::new()
                                        },
                                        on_change: {
                                            let uid = slot.uid;
                                            move |cell: Cell| desk.change(uid, cell)
                                        },
                                        on_act: {
                                            let uid = slot.uid;
                                            move |act| desk.act(uid, act)
                                        },
                                        on_focus: {
                                            let uid = slot.uid;
                                            move |_| active.set(Some(uid))
                                        },
                                        slot,
                                    }
                                }
                            }
                            if can_write {
                                AddCell {
                                    quiet: false,
                                    on_add: move |make| desk.add(usize::MAX, make),
                                }
                            }
                        }
                    }
                } else {
                    DocumentText { desk, can_write }
                }
            },
        }
        if conflict() {
            ConflictDialog {
                on_reload: move |_| {
                    conflict.set(false);
                    spawn(desk.reload());
                },
                on_overwrite: move |_| {
                    conflict.set(false);
                    spawn(desk.save(true));
                },
                on_close: move |_| conflict.set(false),
            }
        }
        match panel() {
            Some(Panel::Explorer) => rsx! {
                Explorer {
                    can_insert,
                    can_profile: can_write && can_run && mode == Mode::Cells && !busy,
                    on_close: move |_| panel.set(None),
                    on_pick: pick,
                    on_profile: move |table: String| desk.profile(&table),
                }
            },
            Some(Panel::Queries) => rsx! {
                Queries {
                    can_write: can_write && mode == Mode::Cells,
                    on_close: move |_| panel.set(None),
                    on_add: move |cell| desk.add(usize::MAX, |name| renamed(cell, name)),
                }
            },
            Some(Panel::Versions) => rsx! {
                Versions {
                    id,
                    active: version.unwrap_or_default(),
                    can_write,
                    on_close: move |_| panel.set(None),
                    on_open: reopen,
                }
            },
            None => rsx! {},
        }
    }
}

/// The document as text; a wrong line is marked.
#[component]
fn DocumentText(desk: Desk, can_write: bool) -> Element {
    let mut text = desk.text;
    let wrong = desk.wrong.read();
    let marks: Vec<LineMark> = wrong
        .iter()
        .filter_map(|v| v.line)
        .map(|line| LineMark {
            line: line as u32,
            severity: MarkSeverity::Error,
        })
        .collect();
    rsx! {
        FunctionCodeEditor {
            value: text(),
            language: if *desk.mode.read() == Mode::Json { CodeLang::Js } else { CodeLang::Yaml },
            readonly: !can_write,
            marks,
            label: t!("nb-document").to_string(),
            oninput: move |v| text.set(v),
        }
    }
}

/// Adds a cell here. `quiet`: between two cells, shown under the pointer or the focus;
/// the one at the end always shows.
#[component]
fn AddCell(quiet: bool, on_add: EventHandler<fn(String) -> Cell>) -> Element {
    let kinds: [(String, fn(String) -> Cell); 4] = [
        (t!("nb-kind-sql").to_string(), |name| Cell::Sql {
            name,
            code: String::new(),
        }),
        (t!("nb-kind-starlark").to_string(), |name| Cell::Starlark {
            name,
            code: String::new(),
        }),
        (t!("nb-kind-chart").to_string(), |name| Cell::Chart {
            name,
            chart: String::new(),
        }),
        (t!("nb-kind-text").to_string(), |name| Cell::Text {
            name,
            text: String::new(),
        }),
    ];
    let row = if quiet {
        "flex h-6 items-center justify-center gap-1 opacity-0 transition-opacity duration-100 focus-within:opacity-100 hover:opacity-100"
    } else {
        "flex items-center justify-center gap-1 py-4"
    };
    rsx! {
        div {
            class: row,
            role: "group",
            aria_label: t!("nb-add-cell").to_string(),
            for (label, make) in kinds {
                button {
                    key: "{label}",
                    class: "inline-flex items-center gap-1 rounded-md px-2 py-0.5 text-xs font-medium text-slate hover:bg-gray-200 hover:text-ink",
                    r#type: "button",
                    onclick: move |_| on_add.call(make),
                    icons::Plus { class: "h-3.5 w-3.5" }
                    "{label}"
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
    let approve = Some(("notebook", id.clone()));
    let list = use_resource(move || {
        let id = id.clone();
        async move { api::notebooks::versions(&id).await }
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
            approve,
            on_close: move |_| on_close.call(()),
            on_open: move |row: VersionRow| on_open.call(row.yaml),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_written_in_the_language_of_its_cell() {
        let (name, code) = (String::new(), String::new());
        let sql = Cell::Sql {
            name: name.clone(),
            code: code.clone(),
        };
        let starlark = Cell::Starlark { name, code };
        let table = Pick::Table("a \"b\".c".into());
        assert_eq!(written(&table, &sql).unwrap(), r#""a ""b"".c""#);
        assert_eq!(written(&table, &starlark).unwrap(), r#"table("a \"b\".c")"#);
    }
}
