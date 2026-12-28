//! Proposals table (proposals.md D374): what a machine proposed, about
//! which objects, with which values, from where; accept or reject. Used by
//! the "To review" page and, filtered, on an object's page.

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::ontology::api::ObjectTypeView;
use pnex_core::ontology::page_render::text;
use pnex_core::ontology::proposal::{
    ApprovalView, AssigneeKind, AssigneeView, DecisionKind, ProposalKind, ProposalStatus,
    ProposalView,
};
use pnex_core::ontology::{PropertyDef, PropertyKind};

use crate::api;
use crate::app::Route;
use crate::components::crud::form::FormDialog;
use crate::components::crud::pager::ListPager;
use crate::components::crud::states::ListStates;
use crate::components::crud::table::{Column, DataTable, RowKey};
use crate::components::ontology::{tr, type_label_of, value_label};
use crate::components::ui::{BTN_PRIMARY_SM, BTN_SECONDARY_SM, FIELD_HELP, FIELD_LABEL, INPUT};
use crate::state::access::can;
use crate::state::toasts;

/// Translated label of a dynamic key (`proposals-kind-…`, `proposals-status-…`),
/// else the raw value.
pub fn label(prefix: &str, value: &str) -> String {
    dioxus_i18n::prelude::i18n()
        .try_translate(&format!("{prefix}-{value}"))
        .unwrap_or_else(|_| value.to_string())
}

/// Who filed a proposal, in words; the raw origin when nothing it points to is left.
pub fn origin_label(p: &ProposalView) -> String {
    let Some(name) = p.origin_name.clone().filter(|n| !n.trim().is_empty()) else {
        return p.origin.clone();
    };
    match p.origin.split(':').next() {
        Some("flow") => t!("proposals-origin-flow", name : name).to_string(),
        Some("agent") => t!("proposals-origin-agent", name : name).to_string(),
        Some("assistant") => t!("proposals-origin-assistant", name : name).to_string(),
        _ => name,
    }
}

/// Each value shown of a proposal: its name, the value it replaces, the value proposed, in
/// the words of the type when it is known.
pub fn value_rows(p: &ProposalView, types: &[ObjectTypeView]) -> Vec<(String, String, String)> {
    let def = matches!(
        p.kind,
        ProposalKind::ObjectCreate | ProposalKind::ObjectUpdate
    )
    .then(|| types.iter().find(|t| t.def.key == p.type_key))
    .flatten();
    let shown = |prop: Option<&PropertyDef>, v: &serde_json::Value| match (prop, v.as_str()) {
        (Some(d), Some(s)) if matches!(d.kind, PropertyKind::Enum { .. }) => value_label(d, s),
        _ => text(v),
    };
    shown_values(p)
        .iter()
        .map(|(k, v)| {
            let prop = def.and_then(|t| t.def.properties.iter().find(|d| &d.key == k));
            let was = p
                .changes
                .iter()
                .find(|c| &c.key == k)
                .map(|c| &c.before)
                .filter(|b| !b.is_null())
                .map_or_else(|| "—".into(), |b| shown(prop, b));
            let name = prop.map_or_else(|| k.replace('_', " "), |d| tr(&d.name, &d.names));
            (name, was, shown(prop, v))
        })
        .collect()
}

/// The detection rules that found something, each with its author, as its licence asks.
pub fn found_by(rules: &serde_json::Value) -> String {
    let one = |r: &serde_json::Value| {
        let title = r["title"].as_str().filter(|t| !t.is_empty());
        let title = title.or(r["id"].as_str())?.to_string();
        Some(match r["author"].as_str().filter(|a| !a.is_empty()) {
            Some(author) => format!("{title} ({author})"),
            None => title,
        })
    };
    let list: Vec<String> = rules
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(one)
        .collect();
    list.join(", ")
}

/// The evidence of a proposal, one line each. It is untrusted text (a site, a model): shown
/// as text only.
pub fn evidence_lines(p: &ProposalView) -> Vec<String> {
    let clues = |v: &serde_json::Value| -> String {
        let one = |c: &serde_json::Value| {
            let names = serde_json::from_value(c["names"].clone()).unwrap_or_default();
            let name = c["name"].as_str().filter(|n| !n.is_empty());
            crate::components::ontology::tr(name.or(c["key"].as_str())?, &names).into()
        };
        let list: Vec<String> = v.as_array().into_iter().flatten().filter_map(one).collect();
        list.join(", ")
    };
    match &p.evidence {
        serde_json::Value::Object(m) => m
            .iter()
            .map(|(k, v)| match k.as_str() {
                "strong_clues" if v.is_array() => t!("proposals-clues-strong", clues : clues(v)),
                "rules" if v.is_array() => t!("proposals-found-by", rules : found_by(v)),
                "rules_unread" => t!("proposals-rules-unread").to_string(),
                "missing" if v.is_array() => {
                    let items: Vec<&str> = v
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|m| m.as_str())
                        .collect();
                    t!("proposals-missing", items : items.join(", "))
                }
                "weak_clues" if v.is_array() => t!("proposals-clues-weak", clues : clues(v)),
                _ => format!("{}: {}", k.replace('_', " "), text(v)),
            })
            .collect(),
        serde_json::Value::Null => Vec::new(),
        v => vec![text(v)],
    }
}

/// `object_id`: only the proposals about it; `origin`: only those of this origin prefix
/// (an agent's, D785); `hide_empty`: render nothing when there is none (object pages).
#[component]
pub fn ProposalsTable(
    #[props(default)] object_id: Option<String>,
    #[props(default)] origin: Option<String>,
    status: ProposalStatus,
    #[props(default)] hide_empty: bool,
) -> Element {
    let page = use_signal(|| 0i64);
    let mut reload = use_signal(|| 0u32);
    let object = object_id.clone();
    let rows = use_resource(move || {
        let (object, origin) = (object.clone(), origin.clone());
        let (p, _) = (page(), reload());
        async move {
            let q = api::proposals::Query {
                object_id: object.as_deref(),
                origin: origin.as_deref(),
                ..Default::default()
            };
            api::proposals::page(status.as_str(), q, p).await
        }
    });
    // Their names only: without them the keys are shown.
    let types = use_resource(|| async { api::ontology::types().await.unwrap_or_default() });
    let can_decide = can("proposals:decide") && status == ProposalStatus::Proposed;
    let (state, list, count) = match &*rows.read() {
        None => (None, Vec::new(), 0),
        Some(Ok(p)) => (Some(Ok(())), p.results.clone(), p.count),
        Some(Err(e)) => (Some(Err(e.clone())), Vec::new(), 0),
    };
    if hide_empty && count == 0 {
        return rsx! {};
    }
    let decide = move |id: String, d: DecisionKind| {
        spawn(async move {
            match api::proposals::decide(&id, d, None, None, None).await {
                Ok(_) => reload.with_mut(|n| *n += 1),
                Err(e) => toasts::error(e),
            }
        });
    };
    // Reject with a reason, or accept with corrected values.
    let mut dialog = use_signal(|| None::<(ProposalView, DecisionKind)>);
    let for_what = types.read().clone().unwrap_or_default();
    let for_values = for_what.clone();
    let mut columns = vec![
        Column::new(
            t!("proposals-col-what").to_string(),
            move |p: &ProposalView| {
                let kind = label("proposals-kind", p.kind.as_str());
                let of = type_label_of(&for_what, &p.type_key);
                let gate = gate_note(p);
                rsx! {
                    span { class: "font-medium text-ink", "{kind}" }
                    span { class: "ml-1 text-xs text-slate", "{of}" }
                    if let Some(g) = gate {
                        span { class: "mt-1 block text-xs text-amber-800", "{g}" }
                    }
                }
            },
        ),
        Column::new(
            t!("proposals-col-objects").to_string(),
            |p: &ProposalView| {
                rsx! {
                    span { class: "flex flex-wrap gap-x-2",
                        for o in p.refs.iter() {
                            Link {
                                key: "{o.id}",
                                class: "text-signal-700 hover:underline",
                                to: Route::OntologyObject { id: o.id.clone() },
                                "{o.title}"
                            }
                        }
                        if let Some(t) = p.title.clone() {
                            span { class: "text-ink", "{t}" }
                        }
                    }
                }
            },
        ),
        Column::new(
            t!("proposals-col-values").to_string(),
            move |p: &ProposalView| {
                let pairs: Vec<String> = value_rows(p, &for_values)
                    .into_iter()
                    .map(|(name, _, now)| format!("{name}: {now}"))
                    .collect();
                let evidence = evidence_lines(p);
                rsx! {
                    span { class: "text-xs text-slate", "{pairs.join(\" · \")}" }
                    for (i, e) in evidence.into_iter().enumerate() {
                        p { key: "{i}", class: "mt-1 text-xs italic text-slate", "{e}" }
                    }
                }
            },
        ),
        Column::new(
            t!("proposals-col-origin").to_string(),
            |p: &ProposalView| {
                let confidence = p
                    .confidence
                    .map(|c| format!(" · {c:.0}"))
                    .unwrap_or_default();
                let origin = origin_label(p);
                rsx! {
                    span { class: "text-xs text-slate", title: "{p.origin}", "{origin}{confidence}" }
                }
            },
        ),
    ];
    if can_decide {
        columns.push(
            Column::new(
                t!("proposals-col-decision").to_string(),
                move |p: &ProposalView| {
                    let a = p.id.clone();
                    let (fix, rej) = (p.clone(), p.clone());
                    // A tool call or a read of a private source runs as proposed.
                    let correctable = !matches!(
                        p.kind,
                        ProposalKind::ToolCall
                            | ProposalKind::OutpostRead
                            | ProposalKind::ManifestApply
                            | ProposalKind::DetectionRuleUpdate
                            | ProposalKind::DetectionException
                            | ProposalKind::ActionRun
                            | ProposalKind::TypeChange
                            | ProposalKind::BranchChange
                    );
                    // A change of a branch is decided beside the others (D1449).
                    if p.kind == ProposalKind::BranchChange {
                        let id = p
                            .values
                            .get("branch")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or_default()
                            .to_string();
                        return rsx! {
                            Link {
                                class: "text-signal-700 hover:underline",
                                to: Route::Branches { id },
                                {t!("proposals-open-branch")}
                            }
                        };
                    }
                    // A voice is decided where it can be heard.
                    if p.kind == ProposalKind::VoiceSpan {
                        let id = p
                            .values
                            .get("media_asset_id")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or_default()
                            .to_string();
                        return rsx! {
                            Link {
                                class: "text-signal-700 hover:underline",
                                to: Route::MediaReview { id },
                                {t!("proposals-listen")}
                            }
                        };
                    }
                    rsx! {
                        span { class: "flex gap-2",
                            button {
                                class: BTN_PRIMARY_SM,
                                r#type: "button",
                                onclick: move |_| decide(a.clone(), DecisionKind::Accept),
                                {t!("proposals-accept")}
                            }
                            if correctable {
                                button {
                                    class: BTN_SECONDARY_SM,
                                    r#type: "button",
                                    onclick: move |_| dialog.set(Some((fix.clone(), DecisionKind::Accept))),
                                    {t!("proposals-correct")}
                                }
                            }
                            button {
                                class: BTN_SECONDARY_SM,
                                r#type: "button",
                                onclick: move |_| dialog.set(Some((rej.clone(), DecisionKind::Reject))),
                                {t!("proposals-reject")}
                            }
                        }
                    }
                },
            )
            .header_sr_only(),
        );
    } else {
        columns.push(Column::new(
            t!("proposals-col-decided").to_string(),
            |p: &ProposalView| {
                // No user and a decision: accepted by an org rule (D377).
                let by = match (&p.decided_by, &p.decided_at) {
                    (Some(name), _) => name.clone(),
                    (None, Some(_)) => {
                        t!("proposals-decided-auto", rule : p.reason.clone().unwrap_or_default())
                            .to_string()
                    }
                    (None, None) => String::new(),
                };
                rsx! {
                    span { class: "text-xs text-slate", "{by}" }
                }
            },
        ));
    }
    rsx! {
        div { "data-testid": "proposals",
            if hide_empty {
                h2 { class: "mb-2 text-sm font-semibold text-ink",
                    {t!("proposals-on-object", count : count)}
                }
            }
            ListStates {
                state,
                is_empty: count == 0,
                empty_message: t!("proposals-empty").to_string(),
                DataTable {
                    columns,
                    rows: list,
                    row_key: RowKey::new(|p: &ProposalView| p.id.clone()),
                }
                ListPager { count, page }
            }
            if let Some((p, d)) = dialog() {
                DecisionDialog {
                    proposal: p,
                    decision: d,
                    on_close: move |_| dialog.set(None),
                    on_done: move |_| {
                        dialog.set(None);
                        reload.with_mut(|n| *n += 1);
                    },
                }
            }
        }
    }
}

/// Reject with a reason, or accept with corrected text values (numbers and
/// booleans stay as proposed).
#[component]
pub fn DecisionDialog(
    proposal: ProposalView,
    decision: DecisionKind,
    on_close: EventHandler<()>,
    on_done: EventHandler<()>,
) -> Element {
    let mut reason = use_signal(String::new);
    let initial = editable(&proposal);
    let mut values = use_signal(move || initial.clone());
    let mut busy = use_signal(|| false);
    let id = proposal.id.clone();
    let submit = move |_| {
        let id = id.clone();
        let reject = decision == DecisionKind::Reject;
        let r = Some(reason()).filter(|r| !r.trim().is_empty());
        let v = (!reject).then(&*values);
        busy.set(true);
        spawn(async move {
            match api::proposals::decide(&id, decision, r, v, None).await {
                Ok(_) => on_done.call(()),
                Err(e) => toasts::error(e),
            }
            busy.set(false);
        });
    };
    let reject = decision == DecisionKind::Reject;
    let fields: Vec<(String, String)> = editable(&proposal)
        .iter()
        .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
        .collect();
    rsx! {
        FormDialog {
            title:
            if reject {
                t!("proposals-reject").to_string()
            } else {
                t!("proposals-correct").to_string()
            },
            submit_label:
            if reject {
                t!("proposals-reject").to_string()
            } else {
                t!("proposals-accept").to_string()
            },
            on_close: move |_| on_close.call(()),
            on_submit: submit,
            busy: busy(),
            valid: true,
            div { class: "space-y-3",
                if reject {
                    label { class: FIELD_LABEL, {t!("proposals-reason")} }
                    textarea {
                        class: INPUT,
                        rows: "3",
                        maxlength: "{pnex_core::ontology::proposal::REASON_MAX}",
                        value: "{reason}",
                        oninput: move |e| reason.set(e.value()),
                    }
                    p { class: FIELD_HELP, {t!("proposals-reason-help")} }
                } else {
                    for (k, v) in fields {
                        label { key: "{k}", class: "block",
                            span { class: FIELD_LABEL, "{k.replace('_', \" \")}" }
                            input {
                                class: INPUT,
                                value: "{v}",
                                oninput: {
                                    let k = k.clone();
                                    move |e: FormEvent| values.with_mut(|m| set_value(m, &k, e.value()))
                                },
                            }
                        }
                    }
                    p { class: FIELD_HELP, {t!("proposals-correct-help")} }
                }
            }
        }
    }
}

/// What the values column shows: a case detection by its detector and span
/// (its key and members are internal; the members are in Objects).
/// An assignee's name: a managed role by its translated label.
pub fn assignee_name(a: &AssigneeView) -> String {
    let managed = ["viewer", "member", "admin", "owner"];
    if a.kind == AssigneeKind::Role && managed.contains(&a.reference.as_str()) {
        t!(&format!("access-managed-{}", a.reference)).to_string()
    } else {
        a.name.clone()
    }
}

/// Approvals given on step `i`.
pub fn given_on(p: &ProposalView, i: usize) -> Vec<&ApprovalView> {
    p.approvals
        .iter()
        .filter(|a| a.step as usize == i)
        .collect()
}

/// Where an open proposal with approval steps stands (proposals.md D1064): the validator
/// agent reading it (agents.md D836), or the step that waits.
pub fn gate_note(p: &ProposalView) -> Option<String> {
    if p.status != ProposalStatus::Proposed {
        return None;
    }
    let (i, s) = p
        .approval
        .iter()
        .enumerate()
        .find(|(i, s)| (given_on(p, *i).len() as u32) < s.count)?;
    if s.who.kind == AssigneeKind::Agent {
        return Some(t!("proposals-gate-validator").to_string());
    }
    if i > 0 && p.approval[0].who.kind == AssigneeKind::Agent {
        return Some(t!("proposals-gate-validated").to_string());
    }
    Some(
        t!(
            "proposals-approval-step",
            step : i + 1,
            steps : p.approval.len(),
            who : assignee_name(&s.who),
            given : given_on(p, i).len(),
            count : s.count
        )
        .to_string(),
    )
}

pub fn shown_values(p: &ProposalView) -> serde_json::Map<String, serde_json::Value> {
    if p.kind == ProposalKind::OutpostRead {
        // What will be read, and where; the id of the outpost says nothing to a person.
        let mut out = p.values.clone();
        out.remove("outpost_id");
        if let Some(serde_json::Value::Object(params)) = out.remove("params") {
            out.extend(params.into_iter().map(|(k, v)| (format!("{{{{{k}}}}}"), v)));
        }
        return out;
    }
    if p.kind == ProposalKind::ActionRun {
        // The action is in the title; the digest of its definition says nothing to a person.
        let params = p.values.get("params").and_then(|v| v.as_object());
        return params.cloned().unwrap_or_default();
    }
    if p.kind == ProposalKind::TypeChange {
        // The plan is read on the proposal.
        return serde_json::Map::new();
    }
    if p.kind == ProposalKind::DetectionException {
        // The exception and the change are read on the proposal.
        let mut out = p.values.clone();
        out.retain(|k, _| k == "rule");
        return out;
    }
    if p.kind == ProposalKind::DetectionRuleUpdate {
        // The comparison is read on the proposal.
        let mut out = p.values.clone();
        out.retain(|k, _| matches!(k.as_str(), "repository" | "version" | "path"));
        return out;
    }
    if p.kind == ProposalKind::ManifestApply {
        // Each object and what changes in it is read on the launch.
        let objects = p.values.get("objects").and_then(|o| o.as_array());
        let names: Vec<&str> = objects
            .into_iter()
            .flatten()
            .filter_map(serde_json::Value::as_str)
            .collect();
        let mut out = serde_json::Map::new();
        out.insert(
            t!("manifest-launch-objects").to_string(),
            names.join(", ").into(),
        );
        return out;
    }
    if p.kind == ProposalKind::VoiceSpan {
        let clock = |k: &str| {
            let s = p
                .values
                .get(k)
                .and_then(serde_json::Value::as_i64)
                .unwrap_or(0)
                / 1_000;
            format!("{}:{:02}:{:02}", s / 3_600, s / 60 % 60, s % 60)
        };
        let mut out = serde_json::Map::new();
        out.insert("from".into(), clock("start_ms").into());
        out.insert("to".into(), clock("end_ms").into());
        return out;
    }
    if p.kind != ProposalKind::CaseEvent {
        return p.values.clone();
    }
    let at = |k: &str| {
        p.values
            .get(k)
            .and_then(serde_json::Value::as_i64)
            .and_then(chrono::DateTime::from_timestamp_millis)
            .map(|t| t.format("%Y-%m-%d %H:%M UTC").to_string())
    };
    let mut out = serde_json::Map::new();
    for (k, v) in [
        ("detector", p.values.get("detector").cloned()),
        ("from", at("from_ms").map(Into::into)),
        ("to", at("to_ms").map(Into::into)),
    ] {
        if let Some(v) = v {
            out.insert(k.into(), v);
        }
    }
    // What a person weighs of an unusual series (D1399), and where it would go.
    let payload = p.values.get("payload");
    if let Some(m) = payload.and_then(|v| v["measures"].as_object()) {
        out.extend(m.clone());
    }
    // What the rules of detection found (D1458), each with its author.
    let rules = payload.and_then(|v| v["rules"].as_array());
    for r in rules.into_iter().flatten() {
        let text = |k: &str| r[k].as_str().unwrap_or_default();
        let level = pnex_core::detection::DetectionLevel::parse(text("level")).unwrap_or_default();
        let found = t!(
            "proposals-rule-found", level : super::detection_fields::level_label(level), count : r["count"]
            .as_i64().unwrap_or_default()
        );
        let author = match text("author") {
            "" => String::new(),
            a => format!(" ({a})"),
        };
        out.insert(text("title").into(), format!("{found}{author}").into());
    }
    for k in ["stream", "environment"] {
        if let Some(v) = payload.and_then(|v| v.get(k)) {
            out.insert(k.into(), v.clone());
        }
    }
    if p.values.get("new_case") == Some(&true.into()) {
        out.insert("case".into(), t!("proposals-new-case").to_string().into());
    }
    out
}

/// What "Correct and accept" edits: the title of a case detection's event,
/// else the proposed values.
fn editable(p: &ProposalView) -> serde_json::Map<String, serde_json::Value> {
    if p.kind != ProposalKind::CaseEvent {
        return p.values.clone();
    }
    let mut out = serde_json::Map::new();
    out.insert("title".into(), p.title.clone().unwrap_or_default().into());
    out
}

fn set_value(values: &mut serde_json::Map<String, serde_json::Value>, key: &str, value: String) {
    values.insert(key.to_string(), serde_json::Value::String(value));
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_case_detection_shows_its_span_and_edits_its_title() {
        let mut p: ProposalView = serde_json::from_value(json!({
            "id": "p", "kind": "case_event", "status": "proposed", "type_key": "event", "refs": [],
            "title": "stop: T-07", "values": {"key": "k", "detector": "stop@1", "members": ["m"],
            "from_ms": 0, "to_ms": 60_000}, "evidence": null, "origin": "detector:stop@1",
            "created_at": "2026-10-23T00:00:00Z"
        }))
        .unwrap();
        assert_eq!(
            serde_json::Value::Object(shown_values(&p)),
            json!({"detector": "stop@1", "from": "1970-01-01 00:00 UTC", "to": "1970-01-01 00:01 UTC"})
        );
        assert_eq!(
            serde_json::Value::Object(editable(&p)),
            json!({"title": "stop: T-07"})
        );
        p.kind = ProposalKind::LinkCreate;
        assert_eq!(shown_values(&p), p.values);
        p.kind = ProposalKind::OutpostRead;
        p.values = json!({"environment": "prod", "outpost_id": "o", "version": 1,
            "params": {"environment": "x", "site_id": 14}})
        .as_object()
        .cloned()
        .unwrap();
        assert_eq!(
            serde_json::Value::Object(shown_values(&p)),
            json!({"environment": "prod", "version": 1, "{{environment}}": "x", "{{site_id}}": 14})
        );
        p.kind = ProposalKind::VoiceSpan;
        p.values = json!({"start_ms": 3_725_000, "end_ms": 3_790_500})
            .as_object()
            .cloned()
            .unwrap();
        assert_eq!(
            serde_json::Value::Object(shown_values(&p)),
            json!({"from": "1:02:05", "to": "1:03:10"})
        );
    }
}
