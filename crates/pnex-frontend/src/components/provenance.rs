//! Who wrote a version, its AI mark and its review (ontology.md D1066), as one
//! line. The server gives user ids: names resolve here, from the org members.

use std::collections::HashMap;

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::provenance::Provenance;

use crate::state::org;

/// Member names of the org they were read for.
static NAMES: GlobalSignal<(Option<i64>, HashMap<i64, String>)> =
    Signal::global(|| (None, HashMap::new()));

/// Name of a user of the current org, `#<id>` until the members are read
/// (or for someone who left).
fn name_of(id: i64) -> String {
    NAMES
        .read()
        .1
        .get(&id)
        .cloned()
        .unwrap_or_else(|| format!("#{id}"))
}

/// Reads the members of the current org once per org. Call it in a component
/// that shows a [`source_label`] itself.
pub fn use_member_names() {
    use_resource(move || async move {
        let current = org::current();
        if current.is_none() || NAMES.peek().0 == current {
            return;
        }
        let Some(id) = current else { return };
        if let Ok(d) = crate::api::orgs::detail(id).await {
            let names = d
                .members
                .iter()
                .map(|m| (m.user_id, crate::pages::access::member_label(m)))
                .collect();
            *NAMES.write() = (current, names);
        }
    });
}

/// Who wrote the version, in words.
pub fn source_label(source_ref: &str) -> String {
    let (kind, rest) = source_ref.split_once(':').unwrap_or((source_ref, ""));
    let id = || rest.parse::<i64>().ok();
    match kind {
        "manual" => id().map(name_of).unwrap_or_else(|| rest.to_string()),
        "assistant" => t!("version-source-assistant", name: id().map(name_of).unwrap_or_default()),
        "flow" => t!(
            "version-source-flow",
            id: rest.split(['@', ':']).next().unwrap_or_default()
        ),
        "agent" => t!("version-source-agent"),
        "pack" => t!(
            "version-source-pack",
            key: rest.split('@').next().unwrap_or_default()
        ),
        "unknown" | "" => t!("version-source-unknown"),
        _ => t!("version-source-other", kind: kind),
    }
}

/// The version a [`ProvenanceLine`] may approve: its kind, object id and number.
#[derive(Clone, PartialEq)]
pub struct ApproveTarget {
    pub kind: &'static str,
    pub id: String,
    pub n: i64,
}

/// The source, then the AI mark with its model, then the review. With
/// `approve`, a person who may write the kind approves an AI version here.
#[component]
pub fn ProvenanceLine(p: Provenance, #[props(default)] approve: Option<ApproveTarget>) -> Element {
    use_member_names();
    let mut approved = use_signal(|| None::<Provenance>);
    let p = approved().unwrap_or(p);
    let pending = p.needs_review().then_some(approve).flatten();
    let reviewed = p.approved_at.as_ref().map(|at| {
        t!(
            "version-approved",
            by: p.approved_by.map(name_of).unwrap_or_default(),
            date: crate::components::badges::date_label(at)
        )
    });
    rsx! {
        span { class: "inline-flex flex-wrap items-center gap-1",
            span { {source_label(&p.source_ref)} }
            if p.ai_generated {
                span {
                    class: "rounded-md bg-violet-50 px-1.5 text-violet-800",
                    title: p.ai_model.clone().unwrap_or_default(),
                    {t!("version-ai")}
                }
            }
            if let Some(text) = reviewed {
                span { class: "rounded-md bg-emerald-50 px-1.5 text-emerald-800", "{text}" }
            } else if p.ai_generated {
                span { class: "rounded-md bg-amber-50 px-1.5 text-amber-800",
                    {t!("version-ai-unreviewed")}
                }
            }
            if let Some(target) = pending {
                button {
                    r#type: "button",
                    class: "rounded-md border border-emerald-300 px-1.5 text-emerald-800 hover:bg-emerald-50",
                    onclick: move |e| {
                        e.stop_propagation();
                        let target = target.clone();
                        spawn(async move {
                            match crate::api::resources::approve_version(
                                    target.kind,
                                    &target.id,
                                    target.n,
                                )
                                .await
                            {
                                Ok(p) => approved.set(Some(p)),
                                Err(e) => crate::state::toasts::error(e),
                            }
                        });
                    },
                    {t!("version-approve")}
                }
            }
        }
    }
}
