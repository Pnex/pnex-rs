//! « Save in »: an editor saves its definition in an open branch instead of the live one
//! (ontology-evolution.md D1449). Shown only to who may change the schema, when a branch is open.

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::ontology::branch::{BranchChangeInput, BranchChangeKind, BranchStatus};
use serde_json::Value;

use crate::api;
use crate::state::access::can;
use crate::state::toasts;

/// The branch chosen, empty for the live definitions.
#[component]
pub fn SaveTo(branch: Signal<String>, compact: Option<bool>) -> Element {
    let open = use_resource(move || async move {
        if !can("ontology.schema:write") {
            return Vec::new();
        }
        let all = api::ontology::branches().await.unwrap_or_default();
        all.into_iter()
            .filter(|b| b.status == BranchStatus::Open)
            .map(|b| (b.id, b.name))
            .collect::<Vec<_>>()
    });
    let open = open.read().clone().unwrap_or_default();
    if open.is_empty() {
        return rsx! {};
    }
    let compact = compact.unwrap_or(false);
    rsx! {
        label { class:
            if compact {
                "flex items-center gap-2 text-xs text-gray-500"
            } else {
                "block text-xs font-medium text-gray-500"
            },
            {t!("branch-save-in")}
            select {
                class:
                if compact {
                    "rounded-md border border-line bg-white px-2 py-1 text-xs text-ink"
                } else {
                    "mt-1 {crate::components::ui::INPUT}"
                },
                "data-testid": "save-to-branch",
                onchange: move |e| branch.set(e.value()),
                option { value: "", {t!("branch-save-live")} }
                for (id, name) in open {
                    option {
                        key: "{id}",
                        value: "{id}",
                        selected: branch() == id,
                        "{name}"
                    }
                }
            }
        }
    }
}

/// Puts the definition in the branch; `true` once it is there.
pub async fn save_in(branch: &str, kind: BranchChangeKind, key: String, def: Value) -> bool {
    let input = BranchChangeInput { kind, key, def };
    match api::ontology::change_in_branch(branch, &input).await {
        Ok(_) => {
            toasts::success("branch-saved-in");
            true
        }
        Err(e) => {
            toasts::error(e);
            false
        }
    }
}
