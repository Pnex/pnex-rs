//! Section "Who decides" of a type (business-automation.md D1412): for each transition
//! made by an agent or a flow, whether it writes at once or who accepts it.

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::ontology::api::{TransitionRule, TransitionRules};
use pnex_core::ontology::schema::Performer;
use pnex_core::ontology::{ObjectTypeDef, PropertyDef};

use crate::api;
use crate::components::assignee_picker::use_assignee_choices;
use crate::components::crud::table::{Column, DataTable, RowKey};
use crate::components::decision_dialog::DecisionDialog;
use crate::components::ontology::{tr, value_label};
use crate::components::routing_editor::steps_label;
use crate::state::toasts;

/// One transition the org chooses the decision of, with its rule.
#[derive(Clone, PartialEq)]
struct Row {
    key: String,
    property: String,
    step: String,
    by: Performer,
    rule: TransitionRule,
}

fn step_label(d: &PropertyDef, from: Option<&str>, to: &str) -> String {
    let from = from.map_or_else(
        || t!("onto-rules-created").to_string(),
        |v| value_label(d, v),
    );
    format!("{from} → {}", value_label(d, to))
}

/// The transitions of agents and flows, each with its rule or the default one.
fn rows_of(def: &ObjectTypeDef, rules: &[TransitionRule]) -> Vec<Row> {
    let mut out = Vec::new();
    for d in &def.properties {
        for t in d.transitions.iter().filter(|t| t.gated()) {
            let Some(by) = t.by else { continue };
            let rule = rules
                .iter()
                .find(|r| r.property == d.key && r.from == t.from && r.to == t.to)
                .cloned()
                .unwrap_or_else(|| TransitionRule {
                    property: d.key.clone(),
                    from: t.from.clone(),
                    to: t.to.clone(),
                    ..Default::default()
                });
            out.push(Row {
                key: format!("{}|{}|{}", d.key, t.from.as_deref().unwrap_or(""), t.to),
                property: tr(&d.name, &d.names),
                step: step_label(d, t.from.as_deref(), &t.to),
                by,
                rule,
            });
        }
    }
    out
}

/// Every rule of the type with `new` in its place.
fn replaced(rows: &[Row], new: TransitionRule) -> Vec<TransitionRule> {
    let same =
        |r: &TransitionRule| r.property == new.property && r.from == new.from && r.to == new.to;
    rows.iter()
        .map(|r| match same(&r.rule) {
            true => new.clone(),
            false => r.rule.clone(),
        })
        // A rule that says nothing is the default one.
        .filter(|r| r.automatic || !r.routing.is_empty())
        .collect()
}

/// Nothing to show on a type without such a transition.
#[component]
pub(super) fn DecisionRules(type_key: String, def: ObjectTypeDef, admin: bool) -> Element {
    if rows_of(&def, &[]).is_empty() {
        return rsx! {};
    }
    rsx! {
        Rules {
            key: "{type_key}",
            type_key: type_key.clone(),
            def,
            admin,
        }
    }
}

#[component]
fn Rules(type_key: String, def: ObjectTypeDef, admin: bool) -> Element {
    let read_key = type_key.clone();
    let mut rules = use_resource(move || {
        let key = read_key.clone();
        async move { api::ontology::transition_rules(&key).await }
    });
    let mut editing = use_signal(|| Option::<String>::None);
    let mut busy = use_signal(|| false);
    let choices = use_assignee_choices();
    let names = choices.read().clone().unwrap_or_default();
    let held = match &*rules.read() {
        None => return rsx! {},
        // Editing over rules that were not read would erase them.
        Some(Err(e)) => {
            let e = crate::api::error_i18n::localize(e);
            return rsx! {
                section { class: super::type_editor::SECTION,
                    p { class: "text-sm text-slate", role: "alert", "{e}" }
                }
            };
        }
        Some(Ok(r)) => r.rules.clone(),
    };
    let rows = rows_of(&def, &held);
    let columns = vec![
        Column::new(t!("onto-rules-step").to_string(), |r: &Row| {
            let (property, step) = (r.property.clone(), r.step.clone());
            rsx! {
                span { class: "font-medium text-ink break-words", "{step}" }
                span { class: "block text-xs text-slate", "{property}" }
            }
        }),
        Column::new(t!("onto-rules-by").to_string(), |r: &Row| {
            let label = match r.by {
                Performer::Agent => t!("onto-rules-by-agent"),
                _ => t!("onto-rules-by-flow"),
            };
            rsx! {
                span { "{label}" }
            }
        }),
        Column::new(t!("onto-rules-decides").to_string(), move |r: &Row| {
            let label = match r.rule.automatic {
                true => t!("onto-rules-automatic").to_string(),
                false => steps_label(&names, &r.rule.routing.approval),
            };
            rsx! {
                span { class: "break-words", "{label}" }
            }
        }),
    ];
    let open = editing().and_then(|k| rows.iter().find(|r| r.key == k).cloned());
    let saved_rows = rows.clone();
    rsx! {
        section {
            class: super::type_editor::SECTION,
            "data-testid": "onto-transition-rules",
            h3 { class: "text-sm font-medium text-gray-900", {t!("onto-rules-title")} }
            p { class: "max-w-prose text-sm text-slate", {t!("onto-rules-help")} }
            DataTable {
                columns,
                rows,
                row_key: RowKey::new(|r: &Row| r.key.clone()),
                on_row_click: move |key: String| {
                    if admin {
                        editing.set(Some(key));
                    }
                },
            }
        }
        if let Some(row) = open {
            DecisionDialog {
                key: "{row.key}",
                title: t!("onto-rules-edit", step : row.step.clone()).to_string(),
                help: t!("onto-rules-edit-help").to_string(),
                automatic_label: t!("onto-rules-automatic-label").to_string(),
                automatic_help: t!("onto-rules-automatic-help").to_string(),
                automatic: row.rule.automatic,
                routing: row.rule.routing.clone(),
                expires_hours: None,
                busy: busy(),
                on_close: move |_| editing.set(None),
                on_save: move |(automatic, routing)| {
                    let new = TransitionRule {
                        automatic,
                        routing,
                        ..row.rule.clone()
                    };
                    let new = TransitionRules {
                        rules: replaced(&saved_rows, new),
                    };
                    let key = type_key.clone();
                    busy.set(true);
                    spawn(async move {
                        match api::ontology::set_transition_rules(&key, &new).await {
                            Ok(_) => {
                                toasts::success("toast-saved");
                                editing.set(None);
                                rules.restart();
                            }
                            Err(e) => toasts::error(e),
                        }
                        busy.set(false);
                    });
                },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saving_one_rule_keeps_the_others() {
        let rule = |to: &str, automatic| TransitionRule {
            property: "status".into(),
            from: Some("open".into()),
            to: to.into(),
            automatic,
            ..Default::default()
        };
        let rows: Vec<Row> = [("a", true), ("b", false), ("c", true)]
            .map(|(to, automatic)| Row {
                key: to.into(),
                property: String::new(),
                step: String::new(),
                by: Performer::Agent,
                rule: rule(to, automatic),
            })
            .into();
        assert_eq!(
            replaced(&rows, rule("a", false)),
            [rule("c", true)],
            "back to a person"
        );
        assert_eq!(
            replaced(&rows, rule("b", true)),
            [rule("a", true), rule("b", true), rule("c", true)]
        );
    }
}
