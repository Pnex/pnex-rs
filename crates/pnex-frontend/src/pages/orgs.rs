//! Organisations — new page (multi-tenant Phase 3): list, creation,
//! active tenant selection, detail (members, roles, rename, deletion).
//!
//! The detail is driven by a local `selected` signal (no parameterized
//! route — route props do not restart `use_resource`;
//! `key: "{id}"` forces the detail to remount on org change).

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::OrgRole;

use crate::api;
use crate::components::badges::date_label;
use crate::components::crud::form::FormDialog;
use crate::components::crud::layout::ListLayout;
use crate::components::crud::pager::{page_slice, ListPager, PAGE_SIZE};
use crate::components::crud::states::ListStates;
use crate::components::crud::table::{Column, DataTable, RowKey};
use crate::components::gerbe::Gerbe;
use crate::components::icons;
use crate::components::ui::INPUT;
use crate::components::ui::{BTN_DANGER, BTN_PRIMARY, BTN_SECONDARY};
use crate::state::{org, session, toasts};

/// Text value of a form field (`FormValue::Text`).
pub fn field(event: &dioxus::events::FormEvent, name: &str) -> String {
    event
        .values()
        .iter()
        .find(|(key, _)| key == name)
        .and_then(|(_, value)| match value {
            dioxus::events::FormValue::Text(text) => Some(text.clone()),
            _ => None,
        })
        .unwrap_or_default()
}

#[component]
pub fn Orgs() -> Element {
    rsx! {
        OrgsPage { initial: None }
    }
}

/// `/orgs/current`: opens straight on the current org's detail (members,
/// LLM providers) — deep-link target of the secrets "used by" chips.
#[component]
pub fn OrgsCurrent() -> Element {
    rsx! {
        OrgsPage { initial: org::current() }
    }
}

#[component]
fn OrgsPage(initial: Option<i64>) -> Element {
    let mut reload = use_signal(|| 0u32);
    let mut selected = use_signal(|| initial);
    let mut new_name = use_signal(String::new);
    let mut creating = use_signal(|| false);
    let mut busy = use_signal(|| false);
    let mut page = use_signal(|| 0i64);

    let list = use_resource(move || async move {
        let _ = reload();
        api::orgs::list().await
    });

    // The org switcher and the rights read the memberships of the session, not this list.
    let refresh = Callback::new(move |_: ()| {
        reload.with_mut(|r| *r += 1);
        spawn(async move {
            match api::user::get_user_info().await {
                Ok(fresh) => session::login(fresh),
                Err(err) => toasts::error(err),
            }
        });
    });

    // Synchronous read of the resource (CRUD base doctrine).
    let (list_state, is_empty, count, rows) = match &*list.value().read() {
        None => (None, false, 0, Vec::new()),
        Some(Ok(all)) => (
            Some(Ok(())),
            all.is_empty(),
            all.len() as i64,
            all.iter()
                .skip((page() * PAGE_SIZE) as usize)
                .take(PAGE_SIZE as usize)
                .cloned()
                .collect(),
        ),
        Some(Err(err)) => (Some(Err(err.clone())), false, 0, Vec::new()),
    };

    // Table columns — the action closures capture the page's `selected`
    // signal; the "current" badge reads org::current() at render
    // (parent render loop, hence reactive).
    let columns = vec![
        Column::new(t!("orgs-col-name").to_string(), move |summary: &pnex_core::OrgSummary| {
            let is_current = org::current() == Some(summary.id);
            rsx! {
                span { class: "mr-2", {summary.name.clone()} }
                if is_current {
                    span { class: "inline-flex items-center px-2 py-0.5 rounded-full text-xs font-medium bg-green-100 text-green-800",
                        {t!("orgs-current")}
                    }
                }
            }
        })
        .with_td_class("font-medium text-gray-900"),
        Column::new(t!("orgs-col-role").to_string(), |summary: &pnex_core::OrgSummary| {
            let (role_badge_class, role_label) = role_badge(summary.role);
            rsx! {
                span { class: "inline-flex items-center px-2.5 py-0.5 rounded-full text-xs font-medium {role_badge_class}",
                    {role_label}
                }
            }
        })
        .secondary(),
        Column::new(t!("orgs-col-tier").to_string(), |summary: &pnex_core::OrgSummary| {
            rsx! { {summary.subscription_tier.clone().unwrap_or_else(|| "—".into())} }
        })
        .with_td_class("text-gray-600").secondary(),
        Column::new(
            t!("common-actions").to_string(),
            move |summary: &pnex_core::OrgSummary| {
                let org_id = summary.id;
                let is_current = org::current() == Some(org_id);
                rsx! {
                    div { class: "flex items-center gap-2",
                        if !is_current {
                            button {
                                class: "px-3 py-1 text-sm bg-gray-100 text-gray-700 rounded-lg hover:bg-gray-200 transition-colors",
                                onclick: move |_| org::set(org_id),
                                {t!("orgs-select")}
                            }
                        }
                        button {
                            class: crate::components::ui::BTN_SECONDARY_SM,
                            onclick: move |_| selected.set(Some(org_id)),
                            {t!("orgs-manage")}
                        }
                    }
                }
            },
        ).actions(),
    ];

    rsx! {
        ListLayout {
            title: t!("orgs-title").to_string(),
            subtitle: Some(t!("orgs-subtitle").to_string()),
            on_refresh: move |_| refresh(()),
            can_write: true,
            // Creation belongs to the list, not to an org's detail.
            add_label: selected().is_none().then(|| t!("orgs-new").to_string()),
            on_add: move |_| creating.set(true),
            match selected() {
                // Detail (remounted on every id change via key)
                Some(org_id) => rsx! {
                    OrgDetail {
                        key: "{org_id}",
                        org_id,
                        on_back: move |_| selected.set(None),
                        on_changed: refresh,
                    }
                },
                None => rsx! {
                    MyInvitations { on_changed: refresh }
                    ListStates {
                        state: list_state,
                        is_empty,
                        empty_message: t!("orgs-empty").to_string(),
                        DataTable {
                            columns,
                            rows,
                            row_key: RowKey::new(|summary: &pnex_core::OrgSummary| summary.id.to_string()),
                        }
                        ListPager { count, page }
                    }
                },
            }
        }
        if creating() {
            FormDialog {
                title: t!("orgs-new").to_string(),
                submit_label: t!("orgs-create").to_string(),
                busy: busy(),
                valid: !new_name().trim().is_empty(),
                on_close: move |_| creating.set(false),
                on_submit: move |_| {
                    let name = new_name().trim().to_string();
                    busy.set(true);
                    spawn(async move {
                        match api::orgs::create(&name).await {
                            Ok(created) => {
                                toasts::success("toast-saved");
                                org::set(created.id);
                                // The list runs oldest first: the new org is the last row.
                                page.set(count / PAGE_SIZE);
                                new_name.set(String::new());
                                creating.set(false);
                            }
                            Err(err) => toasts::error(err),
                        }
                        busy.set(false);
                        refresh(());
                    });
                },
                input {
                    class: INPUT,
                    r#type: "text",
                    aria_label: t!("orgs-new-placeholder"),
                    placeholder: t!("orgs-new-placeholder"),
                    value: "{new_name}",
                    oninput: move |e| new_name.set(e.value()),
                }
            }
        }
    }
}

/// Invitations waiting for the signed-in user's answer (SEC-72): nothing
/// shows while there is none.
#[component]
fn MyInvitations(on_changed: Callback<()>) -> Element {
    let mut reload = use_signal(|| 0u32);
    let invitations = use_resource(move || async move {
        let _ = reload();
        api::orgs::my_invitations().await.unwrap_or_default()
    });
    let rows: Vec<(i64, String, String)> = invitations
        .value()
        .read()
        .iter()
        .flatten()
        .map(|inv| {
            let by = inv.invited_by.clone().unwrap_or_else(|| "—".into());
            let title = t!("orgs-my-invitation", org : inv.org_name.clone(), role : role_badge(inv.role).1, by : by);
            let expires = t!("orgs-invitation-expires", date : date_label(& inv.expires_at));
            (inv.id, title, expires)
        })
        .collect();
    if rows.is_empty() {
        return rsx! {};
    }
    let answer = move |id: i64, accept: bool| {
        spawn(async move {
            let done = if accept {
                api::orgs::accept_invitation(id).await.map(|_| ())
            } else {
                api::orgs::decline_invitation(id).await
            };
            match done {
                Ok(()) => toasts::success("toast-saved"),
                Err(err) => toasts::error(err),
            }
            reload.with_mut(|r| *r += 1);
            on_changed.call(());
        });
    };
    rsx! {
        div { class: "mb-4 bg-white rounded-lg border border-line p-4 md:p-6",
            h3 { class: "text-sm font-semibold text-gray-900 mb-3", {t!("orgs-my-invitations")} }
            div { class: "space-y-2",
                for (id, title, expires) in rows {
                    div {
                        key: "{id}",
                        class: "flex flex-wrap items-center justify-between gap-2 p-3 bg-gray-50 rounded-lg",
                        div { class: "min-w-0",
                            p { class: "truncate text-sm font-medium text-gray-900",
                                {title}
                            }
                            p { class: "text-xs text-gray-600", {expires} }
                        }
                        div { class: "flex shrink-0 items-center gap-2",
                            button {
                                class: BTN_PRIMARY,
                                onclick: move |_| answer(id, true),
                                {t!("orgs-accept-invitation")}
                            }
                            button {
                                class: crate::components::ui::BTN_SECONDARY_SM,
                                onclick: move |_| answer(id, false),
                                {t!("orgs-decline-invitation")}
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Pending invitations of an org, revocable (owner/admin).
#[component]
fn OrgInvitations(org_id: i64, reload: Signal<u32>) -> Element {
    let mut reload = reload;
    let invitations = use_resource(move || async move {
        let _ = reload();
        api::orgs::invitations(org_id).await.unwrap_or_default()
    });
    let rows = invitations.value().read().clone().unwrap_or_default();
    if rows.is_empty() {
        return rsx! {};
    }
    rsx! {
        h4 { class: "mt-4 mb-2 text-xs font-semibold text-gray-700", {t!("orgs-invitations")} }
        div { class: "space-y-2",
            for inv in rows {
                div {
                    key: "{inv.id}",
                    class: "flex items-center justify-between gap-2 p-3 bg-gray-50 rounded-lg",
                    div { class: "min-w-0",
                        p { class: "truncate text-sm font-medium text-gray-900",
                            {inv.email.clone()}
                        }
                        p { class: "text-xs text-gray-600",
                            {role_badge(inv.role).1}
                            " · "
                            {t!("orgs-invitation-expires", date : date_label(& inv.expires_at))}
                        }
                    }
                    button {
                        class: "p-2 text-red-600 hover:bg-red-100 rounded-lg transition-colors",
                        title: t!("orgs-revoke-invitation"),
                        aria_label: t!("orgs-revoke-invitation"),
                        onclick: move |_| {
                            spawn(async move {
                                match api::orgs::revoke_invitation(org_id, inv.id).await {
                                    Ok(()) => toasts::success("toast-saved"),
                                    Err(err) => toasts::error(err),
                                }
                                reload.with_mut(|r| *r += 1);
                            });
                        },
                        icons::Trash2 { class: "h-4 w-4" }
                    }
                }
            }
        }
    }
}

/// Role badge: full literal classes (Tailwind scan).
pub fn role_badge(role: OrgRole) -> (&'static str, String) {
    let label = match role {
        OrgRole::Owner => t!("role-owner"),
        OrgRole::Admin => t!("role-admin"),
        OrgRole::Member => t!("role-member"),
        OrgRole::Viewer => t!("role-viewer"),
    };
    let badge = match role {
        OrgRole::Owner => "bg-signal-100 text-signal-800",
        OrgRole::Admin => "bg-amber-100 text-amber-800",
        OrgRole::Member => "bg-green-100 text-green-800",
        OrgRole::Viewer => "bg-gray-100 text-gray-800",
    };
    (badge, label)
}

#[component]
fn OrgDetail(org_id: i64, on_back: Callback<()>, on_changed: Callback<()>) -> Element {
    let mut reload = use_signal(|| 0u32);
    let mut rename = use_signal(String::new);
    let mut member_email = use_signal(String::new);
    let mut member_role = use_signal(|| OrgRole::Viewer);
    let mut confirm_delete = use_signal(|| false);
    let page = use_signal(|| 0i64);

    let detail = use_resource(move || async move {
        let _ = reload();
        api::orgs::detail(org_id).await
    });

    let refresh = Callback::new(move |_: ()| {
        reload.with_mut(|r| *r += 1);
        on_changed.call(());
    });

    match &*detail.value().read() {
        Some(Ok(detail)) => {
            let can_write = crate::state::access::role_can(detail.role, "orgs.members:write");
            let can_see_invitations =
                crate::state::access::role_can(detail.role, "orgs.invitations:read");
            let is_owner = detail.role == OrgRole::Owner;
            let count = detail.members.len() as i64;
            let members = page_slice(
                &detail.members,
                page().clamp(0, (count - 1).max(0) / PAGE_SIZE),
            );
            let (name, revision) = (detail.name.clone(), detail.revision.clone());
            rsx! {
                div { class: "bg-white rounded-lg border border-line",
                    // Header
                    div { class: "p-4 border-b border-gray-200 flex items-center justify-between gap-4 md:p-6",
                        div { class: "flex min-w-0 items-center gap-3",
                            button {
                                class: "shrink-0 rounded-lg border border-gray-300 p-2.5 text-gray-600 hover:bg-gray-50 transition-colors",
                                title: t!("orgs-back"),
                                aria_label: t!("orgs-back"),
                                onclick: move |_| on_back.call(()),
                                icons::ArrowLeft { class: "h-4 w-4" }
                            }
                            h2 { class: "min-w-0 truncate text-xl font-semibold text-gray-900",
                                {name}
                            }
                        }
                        if is_owner {
                            button {
                                class: "{BTN_DANGER} shrink-0",
                                title: t!("orgs-delete"),
                                aria_label: t!("orgs-delete"),
                                onclick: move |_| confirm_delete.set(true),
                                icons::Trash2 { class: "h-4 w-4" }
                                span { class: "hidden sm:inline", {t!("orgs-delete")} }
                            }
                        }
                    }

                    // Rename (owner/admin)
                    if can_write {
                        form {
                            class: "p-4 border-b border-gray-200 flex gap-2 md:p-6",
                            onsubmit: move |event| {
                                // Blocks the native submit (SPA reload).
                                event.prevent_default();
                                let value = field(&event, "name");
                                let value = value.trim().to_string();
                                if value.is_empty() {
                                    return;
                                }
                                rename.set(String::new());
                                let revision = revision.clone();
                                spawn(async move {
                                    match api::orgs::rename(org_id, &revision, &value).await {
                                        Ok(()) => toasts::success("toast-saved"),
                                        Err(err) => toasts::error(err),
                                    }
                                    refresh(());
                                });
                            },
                            input {
                                class: "{INPUT} flex-1",
                                r#type: "text",
                                name: "name",
                                placeholder: t!("orgs-rename-placeholder"),
                                value: "{rename}",
                            }
                            button { class: BTN_SECONDARY, r#type: "submit", {t!("orgs-rename")} }
                        }
                    }

                    // Members: title, add form (owner/admin), list, then the
                    // role legend as help.
                    div { class: "p-4 border-b border-gray-200 md:p-6",
                        h3 { class: "text-sm font-semibold text-gray-900 mb-3", {t!("orgs-members")} }
                        if can_write {
                            form {
                                class: "mb-4 flex flex-wrap gap-2",
                                onsubmit: move |event| {
                                    // Blocks the native submit (SPA reload).
                                    event.prevent_default();
                                    let email = field(&event, "email");
                                    let email = email.trim().to_string();
                                    if email.is_empty() {
                                        return;
                                    }
                                    member_email.set(String::new());
                                    let role = member_role();
                                    let org_id = org_id;
                                    spawn(async move {
                                        match api::orgs::invite(org_id, &email, role).await {
                                            Ok(_) => toasts::success("toast-invitation-saved"),
                                            Err(err) => toasts::error(err),
                                        }
                                        refresh(());
                                    });
                                },
                                input {
                                    class: "{INPUT} flex-1 min-w-48",
                                    r#type: "email",
                                    name: "email",
                                    placeholder: t!("orgs-email-placeholder"),
                                    value: "{member_email}",
                                }
                                select {
                                    aria_label: t!("orgs-member-role"),
                                    class: INPUT,
                                    onchange: move |event| {
                                        member_role.set(OrgRole::parse(&event.value()).unwrap_or(OrgRole::Viewer))
                                    },
                                    option {
                                        value: "viewer",
                                        selected: member_role() == OrgRole::Viewer,
                                        {t!("role-viewer")}
                                    }
                                    option {
                                        value: "member",
                                        selected: member_role() == OrgRole::Member,
                                        {t!("role-member")}
                                    }
                                    option {
                                        value: "admin",
                                        selected: member_role() == OrgRole::Admin,
                                        {t!("role-admin")}
                                    }
                                    option {
                                        value: "owner",
                                        selected: member_role() == OrgRole::Owner,
                                        {t!("role-owner")}
                                    }
                                }
                                button { class: BTN_PRIMARY, r#type: "submit",
                                    icons::Plus { class: "h-4 w-4 inline mr-1" }
                                    {t!("orgs-add-member")}
                                }
                            }
                        }
                        div { class: "space-y-2",
                            for member in members {
                                {member_row(member, org_id, can_write, refresh, reload)}
                            }
                        }
                        ListPager { count, page }
                        if can_see_invitations {
                            OrgInvitations { org_id, reload }
                        }
                        ul { class: "mt-4 space-y-1 text-xs text-gray-500",
                            li {
                                span { class: "font-medium text-gray-700", {t!("role-owner")} }
                                " — "
                                {t!("orgs-role-help-owner")}
                            }
                            li {
                                span { class: "font-medium text-gray-700", {t!("role-admin")} }
                                " — "
                                {t!("orgs-role-help-admin")}
                            }
                            li {
                                span { class: "font-medium text-gray-700", {t!("role-member")} }
                                " — "
                                {t!("orgs-role-help-member")}
                            }
                            li {
                                span { class: "font-medium text-gray-700", {t!("role-viewer")} }
                                " — "
                                {t!("orgs-role-help-viewer")}
                            }
                        }
                    }

                    // LLM providers of the org (managed by owner/admin)
                    div { class: "p-4 md:p-6",
                        crate::components::llm_providers::LlmProviders { can_manage: can_write }
                    }

                    // Geo providers of the org: basemaps, geocoding, routing.
                    div { class: "p-4 md:p-6",
                        crate::components::geo_providers::GeoProviders { can_manage: can_write }
                    }

                    // Browser endpoints the navigation rules play on (D325).
                    div { class: "p-4 md:p-6",
                        crate::components::browser_endpoints::BrowserEndpoints { can_manage: can_write }
                    }

                    // Web search providers of web_search flow nodes (D360).
                    div { class: "p-4 md:p-6",
                        crate::components::web_search_providers::WebSearchProviders { can_manage: can_write }
                    }
                }

                if confirm_delete() {
                    crate::components::confirm::ConfirmDialog {
                        title: t!("orgs-confirm-delete-title"),
                        message: t!("orgs-confirm-delete-message"),
                        confirm_label: t!("orgs-delete"),
                        on_confirm: move |_| {
                            confirm_delete.set(false);
                            let org_id = org_id;
                            // Leave the detail only once the delete is done:
                            // unmounting first cancelled this task before
                            // the request was sent.
                            spawn(async move {
                                match api::orgs::delete(org_id).await {
                                    Ok(()) => {
                                        toasts::success("toast-org-deleted");
                                        if org::current() == Some(org_id) {
                                            org::clear();
                                        }
                                        refresh(());
                                        on_back.call(());
                                    }
                                    Err(err) => toasts::error(err),
                                }
                            });
                        },
                        on_cancel: move |_| confirm_delete.set(false),
                    }
                }
            }
        }
        Some(Err(err)) => rsx! {
            div { class: "bg-red-50 border border-red-200 rounded-lg p-4 text-sm text-red-700",
                {err.message.clone()}
            }
        },
        None => rsx! {
            div { class: "text-center py-12",
                Gerbe { size: 36 }
            }
        },
    }
}

/// Member row: identity, role (select if write access), removal.
fn member_row(
    member: pnex_core::OrgMember,
    org_id: i64,
    can_write: bool,
    on_changed: Callback<()>,
    mut reload: Signal<u32>,
) -> Element {
    let user_id = member.user_id;
    let role = member.role;
    let display = member
        .full_name
        .clone()
        .or_else(|| member.email.clone())
        .unwrap_or_else(|| format!("#{user_id}"));
    let email = member.email.clone().unwrap_or_default();

    rsx! {
        div {
            key: "{user_id}",
            class: "flex items-center justify-between gap-2 p-3 bg-gray-50 rounded-lg",
            div { class: "min-w-0",
                p { class: "truncate text-sm font-medium text-gray-900", {display} }
                p { class: "truncate text-xs text-gray-600", {email} }
            }
            div { class: "flex shrink-0 items-center gap-2",
                if can_write {
                    select {
                        aria_label: t!("orgs-member-role"),
                        class: "px-2 py-1 border border-gray-300 rounded-lg text-sm bg-white",
                        onchange: move |event| {
                            let new_role = OrgRole::parse(&event.value()).unwrap_or(role);
                            spawn(async move {
                                match api::orgs::update_member(org_id, user_id, new_role).await {
                                    Ok(()) => toasts::success("toast-saved"),
                                    Err(err) => toasts::error(err),
                                }
                                reload.with_mut(|r| *r += 1);
                                on_changed.call(());
                            });
                        },
                        option {
                            value: "viewer",
                            selected: role == OrgRole::Viewer,
                            {t!("role-viewer")}
                        }
                        option {
                            value: "member",
                            selected: role == OrgRole::Member,
                            {t!("role-member")}
                        }
                        option { value: "admin", selected: role == OrgRole::Admin, {t!("role-admin")} }
                        option { value: "owner", selected: role == OrgRole::Owner, {t!("role-owner")} }
                    }
                    button {
                        class: "p-2 text-red-600 hover:bg-red-100 rounded-lg transition-colors",
                        title: t!("orgs-remove-member"),
                        onclick: move |_| {
                            spawn(async move {
                                match api::orgs::remove_member(org_id, user_id).await {
                                    Ok(()) => toasts::success("toast-saved"),
                                    Err(err) => toasts::error(err),
                                }
                                reload.with_mut(|r| *r += 1);
                                on_changed.call(());
                            });
                        },
                        icons::Trash2 { class: "h-4 w-4" }
                    }
                } else {
                    {
                        let (badge, label) = role_badge(role);
                        rsx! {
                            span { class: "inline-flex items-center px-2.5 py-0.5 rounded-full text-xs font-medium {badge}",
                                {label}
                            }
                        }
                    }
                }
            }
        }
    }
}
