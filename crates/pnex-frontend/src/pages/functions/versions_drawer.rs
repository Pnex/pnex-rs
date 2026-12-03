use super::*;
use crate::components::versions_drawer::{VersionRow, VersionsDrawer};

/// Versions of a function in the common drawer (D221): Open loads a
/// version's code and interface into the editor as a draft (saving then
/// creates a new version, append-only).
#[component]
pub(super) fn FunctionVersionsDrawer(
    fn_id: i64,
    current_version: i64,
    can_write: bool,
    on_close: Callback<()>,
    on_load: Callback<(String, pnex_core::FunctionSignature)>,
) -> Element {
    let versions = use_resource(move || async move { api::functions::versions_all(fn_id).await });
    let all = match &*versions.value().read() {
        Some(Ok(v)) => v.clone(),
        _ => Vec::new(),
    };
    let rows = versions.value().read().clone().map(|r| {
        r.map(|list| {
            list.iter()
                .map(|v| VersionRow {
                    version: v.version_number as i32,
                    yaml: v.code.clone(),
                    created_at: v.created_at.clone(),
                    provenance: Some(v.provenance.clone()),
                    note: v.note.clone(),
                })
                .collect()
        })
    });
    rsx! {
        VersionsDrawer {
            rows,
            active_version: current_version as i32,
            can_write,
            approve: Some(("function", fn_id.to_string())),
            on_close: move |_| on_close.call(()),
            on_open: move |row: VersionRow| {
                if let Some(v) = all.iter().find(|v| v.version_number == i64::from(row.version))
                {
                    let sig = pnex_core::FunctionSignature {
                        inputs: v.inputs.clone(),
                        outputs: v.outputs.clone(),
                    };
                    on_load.call((v.code.clone(), sig));
                }
            },
        }
    }
}
