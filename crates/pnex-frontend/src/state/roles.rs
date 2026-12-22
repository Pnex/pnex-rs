//! Roles of the current org's types and link types (external-apps.md D441): the
//! UI names a shared concept (`roles::PERSON`) and asks which type carries it,
//! never a pack's key. Loaded per org by [`use_roles`], again after a pack
//! install ([`reload`]). The same load keeps what the views draw from the
//! schema: the icon of each type, the gathering end of each link type.

use std::collections::BTreeMap;

use dioxus::prelude::*;
use pnex_core::ontology::BundleEnd;

use crate::state::org;

#[derive(Debug, Clone, Default, PartialEq)]
struct Roles {
    org_id: i64,
    /// Role → type key.
    types: BTreeMap<String, String>,
    /// Role → link type key.
    links: BTreeMap<String, String>,
    /// Type key → icon name (D176).
    icons: BTreeMap<String, String>,
    /// Type key → its colour in a case graph (cases.md D1511).
    colors: BTreeMap<String, String>,
    /// Link type key → the end that gathers the other (cases.md D1130).
    bundles: BTreeMap<String, BundleEnd>,
}

static ROLES: GlobalSignal<Option<Roles>> = GlobalSignal::new(|| None);
static RELOAD: GlobalSignal<u32> = GlobalSignal::new(|| 0);

fn loaded() -> Option<Roles> {
    // Outside a running app (unit tests) nothing is loaded.
    dioxus::core::Runtime::try_current()?;
    let org_id = org::current()?;
    ROLES.read().clone().filter(|r| r.org_id == org_id)
}

/// Key of the type carrying `role`; empty when no type of the org does.
// shortcut: before the roles arrive, the role's own word stands for the key (the
// shipped packs use it); a type renamed by its pack shows right after loading.
pub fn type_key(role: &str) -> String {
    match loaded() {
        Some(r) => r.types.get(role).cloned().unwrap_or_default(),
        None => role.to_string(),
    }
}

/// Key of the link type carrying `role`; empty when none does.
pub fn link_key(role: &str) -> String {
    match loaded() {
        Some(r) => r.links.get(role).cloned().unwrap_or_default(),
        None => role.to_string(),
    }
}

/// Keys of the link types carrying `roles`; a role no link type carries is left out.
pub fn link_keys(roles: &[&str]) -> Vec<String> {
    roles
        .iter()
        .map(|r| link_key(r))
        .filter(|k| !k.is_empty())
        .collect()
}

/// Icon name of a type (`cube` before the schema arrives).
pub fn icon(type_key: &str) -> String {
    loaded()
        .and_then(|r| r.icons.get(type_key).cloned())
        .unwrap_or_else(|| crate::components::ontology::system_icon(type_key).to_string())
}

/// The colour token a type declares for the case graph (D1511), if any.
pub fn color(type_key: &str) -> Option<String> {
    loaded().and_then(|r| r.colors.get(type_key).cloned())
}

/// The end of a link type that gathers the other in the Story view.
pub fn bundle_end(link_key: &str) -> Option<BundleEnd> {
    loaded().and_then(|r| r.bundles.get(link_key).copied())
}

/// Is `type_key` the type carrying `role`?
pub fn is(type_key: &str, role: &str) -> bool {
    !type_key.is_empty() && type_key == self::type_key(role)
}

/// Reads the roles again (after a pack install).
pub fn reload() {
    *RELOAD.write() += 1;
}

/// Loads the roles of the current org, again on every org change. Mounted once
/// by the shell.
pub fn use_roles() {
    use_resource(move || {
        let org_id = org::current();
        let _ = RELOAD();
        async move {
            let Some(org_id) = org_id else {
                *ROLES.write() = None;
                return;
            };
            let (Ok(types), Ok(links)) = (
                crate::api::ontology::types().await,
                crate::api::ontology::link_types().await,
            ) else {
                return;
            };
            *ROLES.write() = Some(Roles {
                org_id,
                icons: types
                    .iter()
                    .map(|t| {
                        (
                            t.def.key.clone(),
                            crate::components::ontology::icon_of(&t.def),
                        )
                    })
                    .collect(),
                colors: types
                    .iter()
                    .filter_map(|t| Some((t.def.key.clone(), t.def.color.clone()?)))
                    .collect(),
                bundles: links
                    .iter()
                    .filter_map(|l| Some((l.def.key.clone(), l.def.bundle?)))
                    .collect(),
                types: types
                    .into_iter()
                    .filter_map(|t| Some((t.def.role?, t.def.key)))
                    .collect(),
                links: links
                    .into_iter()
                    .filter_map(|l| Some((l.def.role?, l.def.key)))
                    .collect(),
            });
        }
    });
}
