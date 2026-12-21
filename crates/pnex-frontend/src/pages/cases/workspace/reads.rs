//! Reads of private sources asked from the case, through an outpost (it-operations.md
//! D1334): the outpost announces what its policy allows, the case asks for one of them, and
//! the answer sits on the timeline at its date.

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::ontology::proposal::REASON_MAX;
use pnex_core::outposts::{
    OutpostActionCreate, OutpostActionView, OutpostProposalCreate, OutpostRead, OutpostView,
};
use serde_json::Value;

use super::{model, Ws};
use crate::api;
use crate::components::crud::form::FormDialog;
use crate::components::instruction_picker::{values_given, ParamValues};
use crate::components::ui::{BTN_SECONDARY_SM, FIELD_LABEL, INPUT};
use crate::pages::outposts::{is_open, ReadDrawer};
use crate::state::toasts;

/// When the answer came, else when it was asked.
pub(super) fn at(a: &OutpostActionView) -> Option<i64> {
    model::ms(a.finished_at.as_deref().unwrap_or(&a.created_at))
}

/// The window, widened so that the latest read is on it.
fn widened(win: (i64, i64), reads: &[OutpostActionView]) -> (i64, i64) {
    let last = reads.iter().filter_map(at).max().unwrap_or(win.1);
    if last < win.1 {
        return win;
    }
    (win.0, last + ((last - win.0) / 20).max(60_000))
}

/// Longest title and note an event is given from rows; the note takes 4000 in all.
const TITLE_CHARS: usize = 120;
const NOTE_CHARS: usize = 3900;

fn cut(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    s.chars().take(max).chain(['…']).collect()
}

/// The event some rows of a read make: its title, its start and end, its note. Its dates are
/// those of the first column that holds one in every row, else the date of the read. The
/// note cites the read and keeps the rows, which the read itself loses after a while.
fn retained(a: &OutpostActionView, rows: &[Value]) -> Option<(String, i64, i64, String)> {
    let first = rows.first()?.as_object()?;
    let dates = first.keys().find_map(|k| {
        rows.iter()
            .map(|r| model::ms(r.get(k)?.as_str()?))
            .collect::<Option<Vec<i64>>>()
    });
    let (from, to) = match dates {
        Some(d) => (*d.iter().min()?, *d.iter().max()?),
        None => (at(a)?, at(a)?),
    };
    let words: Vec<&str> = first
        .values()
        .filter_map(Value::as_str)
        .filter(|s| !s.trim().is_empty() && model::ms(s).is_none())
        .collect();
    let title = if words.is_empty() {
        a.name.clone()
    } else {
        cut(&words.join(" · "), TITLE_CHARS)
    };
    let title = match rows.len() {
        1 => title,
        n => format!("{title} (+{})", n - 1),
    };
    let lines: Vec<String> = rows.iter().map(Value::to_string).collect();
    let note = format!(
        "{} · {} v{} · {}\n{}",
        a.environment,
        a.name,
        a.version,
        a.created_at,
        lines.join("\n")
    );
    Some((title, from, to, cut(&note, NOTE_CHARS)))
}

/// Reads the list again; the window only moves when a read was just asked or found.
async fn refresh(ws: Ws, widen: bool) {
    let id = ws.case_id.peek().clone();
    if let Ok(list) = api::outposts::case_reads(&id).await {
        let (mut reads, mut window) = (ws.reads, ws.window);
        if widen && !list.is_empty() {
            let win = *window.peek();
            window.set(widened(win, &list));
        }
        reads.set(list);
    }
}

/// Button of the timeline bar, its dialogs, and the list kept up to date.
#[component]
pub(super) fn AskRead() -> Element {
    let ws = use_context::<Ws>();
    let mut asking = use_signal(|| false);
    let mut open = ws.read_open;
    rsx! {
        button {
            class: "{BTN_SECONDARY_SM} h-8",
            r#type: "button",
            title: t!("cw-read-ask-help"),
            "data-testid": "case-read-ask",
            onclick: move |_| asking.set(true),
            {t!("cw-read-ask")}
        }
        if asking() {
            AskDialog {
                on_close: move |_| asking.set(false),
                on_asked: move |id: String| {
                    asking.set(false);
                    open.set(Some(id));
                },
            }
        }
    }
}

/// Follows the reads of the case; draws the one opened. Lives as long as the workspace.
#[component]
pub(super) fn Follow() -> Element {
    let ws = use_context::<Ws>();
    let mut open = ws.read_open;
    use_future(move || async move {
        // The first window comes with the case.
        while ws.data.peek().is_none() {
            crate::util::sleep(std::time::Duration::from_millis(200)).await;
        }
        refresh(ws, true).await;
        loop {
            crate::util::sleep(std::time::Duration::from_secs(3)).await;
            if ws.reads.peek().iter().any(|a| is_open(a.state)) {
                refresh(ws, false).await;
            }
        }
    });
    let on_retain = use_callback(move |(read, rows): (OutpostActionView, Vec<Value>)| {
        let Some((title, from, to, note)) = retained(&read, &rows) else {
            return;
        };
        let mut window = ws.window;
        let (a, b) = *window.peek();
        // The fact is often older than the window of the case: show it.
        window.set((a.min(from - 60_000), b.max(to + 60_000)));
        ws.create_noted_event(title, from, to, Vec::new(), Some(note));
        open.set(None);
    });
    rsx! {
        if let Some(id) = open() {
            ReadDrawer {
                key: "{id}",
                id: id.clone(),
                on_close: move |_| open.set(None),
                on_retain: ws.can_write.then_some(on_retain),
            }
        }
    }
}

#[component]
fn AskDialog(on_close: Callback<()>, on_asked: Callback<String>) -> Element {
    let ws = use_context::<Ws>();
    // shortcut: the first 100 outposts, add a search when an org has more.
    let outposts = use_resource(|| async { api::outposts::list(100, 0).await });
    let mut outpost = use_signal(String::new);
    let mut chosen = use_signal(|| None::<usize>);
    let mut values = use_signal(serde_json::Map::new);
    let mut reason = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let (list, error) = match &*outposts.read() {
        None => (None, None),
        Some(Ok(p)) => (Some(p.results.clone()), None),
        Some(Err(e)) => (None, Some(e.to_string())),
    };
    let able: Vec<OutpostView> = list
        .iter()
        .flatten()
        .filter(|o| !o.reads.is_empty())
        .cloned()
        .collect();
    let nothing = list.is_some() && able.is_empty();
    let current = able.iter().find(|o| o.id == outpost()).cloned();
    let reads = current
        .as_ref()
        .map(|o| o.reads.clone())
        .unwrap_or_default();
    let read: Option<OutpostRead> = chosen().and_then(|i| reads.get(i).cloned());
    let guarded = read.as_ref().is_some_and(|r| r.approval);
    let valid = read
        .as_ref()
        .is_some_and(|r| values_given(&r.params, &values.read()))
        && !(guarded && reason.read().trim().is_empty());
    let wanted = read.clone();
    let submit_label = if guarded {
        t!("cw-read-propose")
    } else {
        t!("cw-read-send")
    };
    let proposed = t!("cw-read-proposed").to_string();
    rsx! {
        FormDialog {
            title: t!("cw-read-ask").to_string(),
            submit_label: submit_label.to_string(),
            on_close,
            busy: busy(),
            valid,
            on_submit: move |_| {
                let Some(r) = wanted.clone() else {
                    return;
                };
                let input = OutpostActionCreate {
                    name: r.name,
                    version: r.version,
                    params: values(),
                    case_id: ws.case_id.peek().clone(),
                };
                busy.set(true);
                let proposed = proposed.clone();
                spawn(async move {
                    if guarded {
                        let body = OutpostProposalCreate {
                            read: input,
                            reason: reason.peek().clone(),
                        };
                        match api::outposts::propose(&outpost.peek().clone(), &body).await {
                            Ok(_) => {
                                toasts::success(proposed);
                                on_close.call(());
                            }
                            Err(e) => {
                                toasts::error(e);
                                busy.set(false);
                            }
                        }
                        return;
                    }
                    match api::outposts::ask(&outpost.peek().clone(), &input).await {
                        Ok(a) => {
                            refresh(ws, true).await;
                            on_asked.call(a.id);
                        }
                        Err(e) => {
                            toasts::error(e);
                            busy.set(false);
                        }
                    }
                });
            },
            if let Some(e) = error {
                p { class: "text-sm text-alarm", "{e}" }
            }
            if nothing {
                p { class: "text-sm text-slate", {t!("cw-read-none")} }
            } else {
                div {
                    label { r#for: "case-read-outpost", class: FIELD_LABEL,
                        {t!("outposts-col-environment")}
                    }
                    select {
                        id: "case-read-outpost",
                        class: INPUT,
                        onchange: move |e| {
                            outpost.set(e.value());
                            chosen.set(None);
                            values.set(serde_json::Map::new());
                        },
                        option { value: "", selected: outpost().is_empty(), {t!("prompts-param-pick")} }
                        for o in able {
                            option {
                                key: "{o.id}",
                                value: "{o.id}",
                                selected: o.id == outpost(),
                                "{o.environment}"
                            }
                        }
                    }
                    if current.as_ref().is_some_and(|o| !o.online) {
                        p { class: "mt-1 text-xs text-alarm", {t!("cw-read-offline")} }
                    }
                }
                if current.is_some() {
                    div {
                        label { r#for: "case-read-name", class: FIELD_LABEL,
                            {t!("outposts-read-name")}
                        }
                        select {
                            id: "case-read-name",
                            class: INPUT,
                            onchange: move |e| {
                                chosen.set(e.value().parse().ok());
                                values.set(serde_json::Map::new());
                            },
                            option { value: "", selected: chosen().is_none(),
                                {t!("prompts-param-pick")}
                            }
                            for (i, r) in reads.iter().enumerate() {
                                option {
                                    key: "{i}",
                                    value: "{i}",
                                    selected: chosen() == Some(i),
                                    "{r.name} v{r.version}"
                                }
                            }
                        }
                    }
                }
                if let Some(r) = read {
                    ParamValues {
                        params: r.params,
                        prefix: "read-".to_string(),
                        values,
                    }
                    if guarded {
                        div {
                            label { r#for: "case-read-reason", class: FIELD_LABEL,
                                {t!("cw-read-reason")}
                            }
                            textarea {
                                id: "case-read-reason",
                                class: "{INPUT} min-h-20",
                                maxlength: REASON_MAX as i64,
                                value: "{reason}",
                                oninput: move |e| reason.set(e.value()),
                            }
                            p { class: "mt-1 text-xs text-slate", {t!("cw-read-approval")} }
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

    fn read() -> OutpostActionView {
        serde_json::from_value(serde_json::json!({
            "id": "a", "outpost_id": "o", "environment": "prod", "name": "events", "version": 1,
            "params": {}, "requested_by": "user:1", "case_id": "c", "proposal_id": null,
            "state": "succeeded", "code": null, "row_count": 2, "truncated": false, "rows": null,
            "duration_ms": 1, "created_at": "1970-01-01T00:10:00Z",
            "finished_at": "1970-01-01T00:10:00Z",
        }))
        .unwrap()
    }

    #[test]
    fn rows_make_an_event_at_their_own_dates_that_cites_the_read() {
        let row = |at: &str| serde_json::json!({ "at": at, "count": 1, "reason": "Killing" });
        let rows = [row("1970-01-01T00:02:00Z"), row("1970-01-01T00:01:00Z")];
        let (title, from, to, note) = retained(&read(), &rows).unwrap();
        assert_eq!(
            (title.as_str(), from, to),
            ("Killing (+1)", 60_000, 120_000)
        );
        assert!(note.starts_with("prod · events v1 · 1970-01-01T00:10:00Z\n{"));
        assert_eq!(note.lines().count(), 3);
    }

    #[test]
    fn rows_without_a_date_take_the_one_of_the_read_and_a_long_row_is_cut() {
        let rows = [serde_json::json!({ "line": "é".repeat(5000), "at": null })];
        let (title, from, to, note) = retained(&read(), &rows).unwrap();
        assert_eq!((from, to), (600_000, 600_000));
        assert_eq!(title.chars().count(), TITLE_CHARS + 1);
        assert_eq!(note.chars().count(), NOTE_CHARS + 1);
        let (title, ..) = retained(&read(), &[serde_json::json!({ "n": 1 })]).unwrap();
        assert_eq!(title, "events");
        assert!(retained(&read(), &[]).is_none());
    }

    #[test]
    fn the_window_grows_to_show_a_read_and_never_shrinks() {
        let read = |finished: Option<&str>| OutpostActionView {
            id: "a".into(),
            outpost_id: "o".into(),
            environment: "prod".into(),
            name: "r".into(),
            version: 1,
            params: Default::default(),
            requested_by: "user:1".into(),
            case_id: "c".into(),
            proposal_id: None,
            state: pnex_core::outposts::OutpostActionState::Queued,
            code: None,
            row_count: None,
            truncated: false,
            rows: None,
            things: Vec::new(),
            duration_ms: None,
            created_at: "1970-01-01T00:10:00Z".into(),
            finished_at: finished.map(Into::into),
        };
        assert_eq!(at(&read(None)), Some(600_000));
        assert_eq!(at(&read(Some("1970-01-01T00:11:00Z"))), Some(660_000));
        assert_eq!(widened((0, 900_000), &[read(None)]), (0, 900_000));
        assert_eq!(widened((0, 1_000), &[read(None)]), (0, 660_000));
        assert_eq!(widened((0, 1_000), &[]), (0, 61_000));
    }
}
