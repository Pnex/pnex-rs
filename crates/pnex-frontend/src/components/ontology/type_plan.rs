//! What a change of an object type does, before it is written (ontology-evolution.md D1510): shown in
//! the type editor before saving, and on the proposal of a machine.

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::ontology::api::{ObjectTypeInput, ObjectTypeView};
use pnex_core::ontology::conversion::{Breaking, Conversion, ConversionOp};
use pnex_core::ontology::proposal::ProposalView;
use pnex_core::ontology::type_plan::{
    Dependent, DependentKind, Effect, TypeLock, TypePlan, TypeRule,
};
use serde_json::{json, Map, Value};

use crate::api;
use crate::api::error_i18n::localize;
use crate::app::Route;
use crate::components::badges::date_label;
use crate::components::crud::layout::PRIMARY_BTN;
use crate::components::modal::{Modal, MODAL_FOOTER};
use crate::components::ui::{BTN_SECONDARY, BTN_SECONDARY_SM, FIELD_LABEL, INPUT};
use crate::pages::ontology::conversions::{reason_text, ConversionDialog};
use crate::state::toasts;

fn kind_label(kind: DependentKind) -> String {
    match kind {
        DependentKind::Flow => t!("onto-plan-kind-flow"),
        DependentKind::Rule => t!("onto-plan-kind-rule"),
        DependentKind::Dashboard => t!("onto-plan-kind-dashboard"),
        DependentKind::Page => t!("onto-plan-kind-page"),
        DependentKind::App => t!("onto-plan-kind-app"),
        DependentKind::Agent => t!("onto-plan-kind-agent"),
        DependentKind::Import => t!("onto-plan-kind-import"),
        DependentKind::ObjectSet => t!("onto-plan-kind-set"),
        DependentKind::RowPolicy => t!("access-tab-visible-objects"),
    }
    .to_string()
}

/// Where a dependent is edited.
fn route(d: &Dependent) -> Route {
    let id = d.id.clone();
    match d.kind {
        DependentKind::Flow => Route::Flows { id },
        DependentKind::Rule => Route::Rules {},
        DependentKind::Dashboard => Route::Dashboards {
            id,
            mode: "edit".into(),
        },
        DependentKind::Page => Route::Docs { id },
        DependentKind::App => Route::AppBuild { app: id },
        DependentKind::Agent => Route::HostedAgents {},
        // `<pack>/<key>`: a pipeline a pack ships.
        DependentKind::Import => match d.id.split_once('/') {
            Some((pack, key)) => Route::PackPipeline {
                pack: pack.into(),
                pipeline: key.into(),
            },
            None => Route::PipelineStudio { id },
        },
        DependentKind::ObjectSet => Route::Ontology {
            tab: String::new(),
            type_key: String::new(),
            filter: String::new(),
        },
        DependentKind::RowPolicy => Route::Access {
            tab: "visible-objects".into(),
        },
    }
}

fn rule_label(rule: &TypeRule) -> String {
    match rule {
        TypeRule::WriteRole => t!("onto-write-role"),
        TypeRule::Containment => t!("onto-containment"),
        TypeRule::Other => t!("onto-plan-rule-other"),
        TypeRule::PersonOnly => t!("onto-plan-rule-person"),
    }
    .to_string()
}

fn conversion_text(c: &Conversion) -> String {
    let p = c.property.clone();
    match c.op {
        ConversionOp::Cast => t!("onto-plan-conv-cast", property: p),
        ConversionOp::Move => {
            t!("onto-plan-conv-move", property: p, to: c.to.clone().unwrap_or_default())
        }
        ConversionOp::Fill => {
            let value = match &c.value {
                Some(Value::String(s)) => s.clone(),
                v => v.clone().unwrap_or_default().to_string(),
            };
            t!("onto-plan-conv-fill", property: p, value: value)
        }
        ConversionOp::Drop => t!("onto-plan-conv-drop", property: p),
        ConversionOp::Map => {
            let pairs = c.values.iter().flatten().map(|(a, b)| format!("{a} → {b}"));
            t!("onto-plan-conv-map", property: p, values: pairs.collect::<Vec<_>>().join(", "))
        }
        ConversionOp::Scale => {
            let factor = c.factor.unwrap_or(1.0).to_string();
            t!("onto-plan-conv-scale", property: p, factor: factor)
        }
        ConversionOp::Keep => t!("onto-plan-conv-keep", property: p),
    }
    .to_string()
}

/// One group of dependents with the same effect.
#[component]
fn Group(effect: Effect, dependents: Vec<Dependent>, hidden: i64) -> Element {
    if dependents.is_empty() && hidden == 0 {
        return rsx! {};
    }
    let count = dependents.len() as i64 + hidden;
    let (title, tone) = match effect {
        Effect::Broken => (t!("onto-plan-broken", count: count), "text-alarm"),
        Effect::Changed => (t!("onto-plan-changed", count: count), "text-amber-800"),
        Effect::None => (t!("onto-plan-none", count: count), "text-slate"),
    };
    let title = title.to_string();
    rsx! {
        section { class: "space-y-1", "data-plan-effect": "{effect:?}",
            h4 { class: "text-sm font-semibold {tone}", "{title}" }
            ul { class: "divide-y divide-ground rounded-md border border-line",
                for d in dependents {
                    li {
                        key: "{d.kind:?}-{d.id}",
                        class: "flex flex-wrap items-baseline gap-x-2 px-2.5 py-1.5 text-sm",
                        span { class: "w-32 shrink-0 text-xs text-slate", {kind_label(d.kind)} }
                        Link {
                            class: "min-w-0 wrap-anywhere text-signal underline",
                            new_tab: true,
                            to: route(&d),
                            "{d.name}"
                        }
                        if !d.properties.is_empty() {
                            code { class: "text-xs text-slate wrap-anywhere",
                                {d.properties.join(", ")}
                            }
                        }
                    }
                }
                if hidden > 0 {
                    li { class: "px-2.5 py-1.5 text-sm text-slate",
                        {t!("onto-plan-hidden", count : hidden)}
                    }
                }
            }
        }
    }
}

/// The plan as a person reads it: what is worst comes first.
#[component]
pub fn PlanView(plan: TypePlan, conversions: Vec<Conversion>) -> Element {
    let of = |e: Effect| -> Vec<Dependent> {
        let same = plan.dependents.iter().filter(|d| d.effect == e);
        same.cloned().collect()
    };
    let fields = [
        (t!("onto-plan-added").to_string(), plan.added.join(", ")),
        (t!("onto-plan-removed").to_string(), plan.removed.join(", ")),
        (
            t!("onto-plan-modified").to_string(),
            plan.changed.join(", "),
        ),
    ];
    let rules: Vec<String> = plan.rules.iter().map(rule_label).collect();
    let wrong: Vec<Breaking> = plan.unresolved.clone();
    rsx! {
        div { class: "space-y-4", "data-testid": "onto-plan",
            if let Some(lock) = plan.lock.clone() {
                LockNote { lock }
            }
            dl { class: "grid grid-cols-[8rem_1fr] gap-x-2 gap-y-1 text-sm",
                for (name, keys) in fields.into_iter().filter(|(_, k)| !k.is_empty()) {
                    dt { key: "{name}", class: "text-slate", "{name}" }
                    dd { class: "wrap-anywhere text-ink",
                        code { "{keys}" }
                    }
                }
                if !rules.is_empty() {
                    dt { class: "text-slate", {t!("onto-plan-rules")} }
                    dd { class: "text-ink", {rules.join(", ")} }
                }
                dt { class: "text-slate", {t!("onto-plan-objects")} }
                dd { class: "text-ink", "{plan.objects}" }
            }
            if !wrong.is_empty() {
                section { class: "space-y-1",
                    h4 { class: "text-sm font-semibold text-alarm", {t!("onto-plan-unresolved")} }
                    ul { class: "space-y-1 text-sm text-ink",
                        for b in wrong {
                            li { key: "{b.property}-{b.reason:?}",
                                code { "{b.property}" }
                                " · "
                                {reason_text(&b, "")}
                            }
                        }
                    }
                }
            }
            if !conversions.is_empty() {
                section { class: "space-y-1",
                    h4 { class: "text-sm font-semibold text-ink", {t!("onto-plan-conversions")} }
                    ul { class: "space-y-1 text-sm text-ink",
                        for (i, c) in conversions.iter().enumerate() {
                            li { key: "{i}", {conversion_text(c)} }
                        }
                    }
                }
            }
            Group {
                effect: Effect::Broken,
                dependents: of(Effect::Broken),
                hidden: plan.hidden.broken,
            }
            Group {
                effect: Effect::Changed,
                dependents: of(Effect::Changed),
                hidden: plan.hidden.changed,
            }
            Group {
                effect: Effect::None,
                dependents: of(Effect::None),
                hidden: plan.hidden.none,
            }
            p { class: "text-xs text-slate", {t!("onto-plan-limits")} }
        }
    }
}

/// Before saving: the person reads the plan, then applies it.
#[component]
pub fn PlanDialog(
    plan: TypePlan,
    conversions: Vec<Conversion>,
    busy: bool,
    on_close: Callback<()>,
    on_apply: Callback<()>,
) -> Element {
    rsx! {
        Modal {
            title: t!("onto-plan-title").to_string(),
            max_width: "sm:max-w-xl",
            on_close,
            div { class: "space-y-4",
                PlanView { plan, conversions }
                div { class: MODAL_FOOTER,
                    button {
                        class: BTN_SECONDARY,
                        r#type: "button",
                        onclick: move |_| on_close.call(()),
                        {t!("common-cancel")}
                    }
                    button {
                        class: PRIMARY_BTN,
                        r#type: "button",
                        "data-testid": "onto-plan-apply",
                        disabled: busy,
                        onclick: move |_| on_apply.call(()),
                        {t!("onto-plan-apply")}
                    }
                }
            }
        }
    }
}

#[component]
pub fn LockNote(lock: TypeLock) -> Element {
    let at = date_label(&lock.at);
    let line = match lock.by.clone() {
        Some(by) => t!("onto-lock-by", by: by, at: at),
        None => t!("onto-lock-at", at: at),
    }
    .to_string();
    rsx! {
        div {
            class: "rounded-md bg-amber-50 px-3 py-2 text-sm text-amber-900",
            "data-testid": "onto-lock-note",
            p { class: "font-medium", "{line}" }
            p { class: "wrap-anywhere", "{lock.reason}" }
            p { class: "mt-1 text-xs", {t!("onto-lock-help")} }
        }
    }
}

/// Locks or unlocks a type; the reason goes to the journal of the organization.
#[component]
pub fn LockDialog(
    type_key: String,
    locked: bool,
    on_close: Callback<()>,
    on_done: Callback<ObjectTypeView>,
) -> Element {
    let mut reason = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let (title, act) = match locked {
        true => (t!("onto-unlock-title"), t!("onto-unlock")),
        false => (t!("onto-lock-title"), t!("onto-lock")),
    };
    let (title, act) = (title.to_string(), act.to_string());
    let send = move |_| {
        let key = type_key.clone();
        busy.set(true);
        spawn(async move {
            match api::ontology::lock_type(&key, !locked, reason.peek().trim()).await {
                Ok(v) => on_done.call(v),
                Err(e) => toasts::error(e),
            }
            busy.set(false);
        });
    };
    rsx! {
        Modal { title, max_width: "sm:max-w-md", on_close,
            div { class: "space-y-4",
                p { class: "text-sm text-slate", {t!("onto-lock-help")} }
                div {
                    label { class: FIELD_LABEL, r#for: "onto-lock-reason", {t!("onto-lock-reason")} }
                    textarea {
                        id: "onto-lock-reason",
                        class: INPUT,
                        rows: "3",
                        maxlength: pnex_core::ontology::type_plan::LOCK_REASON_MAX as i64,
                        value: "{reason}",
                        oninput: move |e| reason.set(e.value()),
                    }
                }
                div { class: MODAL_FOOTER,
                    button {
                        class: BTN_SECONDARY,
                        r#type: "button",
                        onclick: move |_| on_close.call(()),
                        {t!("common-cancel")}
                    }
                    button {
                        class: PRIMARY_BTN,
                        r#type: "button",
                        "data-testid": "onto-lock-send",
                        disabled: busy() || reason.read().trim().is_empty(),
                        onclick: send,
                        "{act}"
                    }
                }
            }
        }
    }
}

/// What a person read of a change a machine proposed: its fingerprint, and the conversions
/// they gave in place of the proposed ones.
#[derive(Debug, Clone, PartialEq)]
pub struct ReadChange {
    pub proposal: String,
    pub fingerprint: String,
    pub values: Option<Map<String, Value>>,
}

/// The change of a type a machine proposed, planned on the type as it is now.
#[component]
pub fn TypeChange(
    proposal: ProposalView,
    refresh: u32,
    on_read: EventHandler<ReadChange>,
) -> Element {
    let mut given = use_signal(|| None::<Vec<Conversion>>);
    let mut editing = use_signal(|| false);
    let read = |k: &str| proposal.values.get(k).cloned().unwrap_or_default();
    let Ok(def) = serde_json::from_value::<pnex_core::ontology::ObjectTypeDef>(read("def")) else {
        return rsx! {
            p { class: "text-sm text-slate", {t!("proposals-changes-none")} }
        };
    };
    let proposed: Vec<Conversion> = serde_json::from_value(read("conversions")).unwrap_or_default();
    let conversions = given().unwrap_or(proposed);
    let input = ObjectTypeInput {
        def: def.clone(),
        expected_version: None,
        conversions: conversions.clone(),
        plan: None,
    };
    let (id, corrected) = (proposal.id.clone(), given.read().is_some());
    let shown = use_resource(use_reactive!(
        |(input, id, corrected, refresh)| async move {
            let _ = refresh;
            let held = api::ontology::get_type(&input.def.key).await?;
            let plan = api::ontology::plan_type(&input.def.key, &input).await?;
            let values = corrected
                .then(|| Map::from_iter([("conversions".to_string(), json!(input.conversions))]));
            on_read.call(ReadChange {
                proposal: id,
                fingerprint: plan.fingerprint.clone(),
                values,
            });
            Ok::<_, crate::api::error::ApiError>((held, plan))
        }
    ));
    let state = shown.read();
    let (held, plan) = match &*state {
        None => {
            return rsx! {
                p { class: "text-sm text-slate", {t!("common-loading")} }
            }
        }
        Some(Err(e)) => {
            return rsx! {
                p { class: "text-sm text-alarm", role: "alert", {localize(e)} }
            }
        }
        Some(Ok(r)) => r.clone(),
    };
    let needed = plan.conversions_needed.clone();
    rsx! {
        section { class: "space-y-3",
            h3 { class: "text-sm font-semibold text-ink", {t!("proposals-changes")} }
            PlanView { plan, conversions }
            if !needed.is_empty() {
                button {
                    class: BTN_SECONDARY_SM,
                    r#type: "button",
                    "data-testid": "onto-plan-correct",
                    onclick: move |_| editing.set(true),
                    {t!("onto-plan-correct")}
                }
            }
        }
        if editing() {
            ConversionDialog {
                breaking: needed.clone(),
                stored: held.def.properties.clone(),
                properties: def.properties.clone(),
                busy: false,
                on_close: move |_| editing.set(false),
                on_convert: move |c: Vec<Conversion>| {
                    given.set(Some(c));
                    editing.set(false);
                },
            }
        }
    }
}
