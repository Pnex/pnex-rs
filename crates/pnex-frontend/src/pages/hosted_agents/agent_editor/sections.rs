//! Lists of an agent's record: variables, outputs, repositories, test services, caches and
//! pinned skills. A repository and a test service show one line, edited in the right drawer.

use dioxus::prelude::*;
use dioxus_i18n::t;
use uuid::Uuid;

use super::{CacheDraft, Draft, Panel, ServiceDraft};
use crate::components::icons;
use crate::components::instruction_picker::use_instructions;
use crate::components::secret_field::{SecretDraft, SecretField};
use crate::components::side_drawer::SideDrawer;
use crate::components::ui::{BTN_GHOST, BTN_SECONDARY_SM, FIELD_LABEL, INPUT};
use pnex_core::agent_runs::{ArtifactOutput, RunRepo, GENERATED};
use pnex_core::ai_instructions::{InstructionKind, SkillPin};
use pnex_core::SecretFieldView;

/// A line of the record, opened in the right drawer.
#[component]
fn OpenLine(title: String, detail: String, active: bool, on_open: EventHandler<()>) -> Element {
    rsx! {
        button {
            class:
            if active {
                "flex w-full items-center gap-3 px-3 py-2 text-left bg-signal-soft focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-signal"
            } else {
                "flex w-full items-center gap-3 px-3 py-2 text-left hover:bg-gray-50 focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-signal"
            },
            r#type: "button",
            onclick: move |_| on_open.call(()),
            span { class: "min-w-0 flex-1",
                span { class: "block truncate font-mono text-sm text-ink", {title} }
                span { class: "block truncate text-xs text-slate", {detail} }
            }
            icons::ChevronRight { class: "h-4 w-4 shrink-0 text-slate" }
        }
    }
}

const LINES: &str = "divide-y divide-line overflow-hidden rounded-lg border border-line";

/// `https://host/team/app.git` → `team/app`.
fn repo_name(url: &str) -> String {
    let path = url.split_once("://").map_or(url, |(_, rest)| rest);
    let path = path.split_once('/').map_or(path, |(_, rest)| rest);
    path.trim_end_matches(".git").to_string()
}

/// A heading with its add button.
#[component]
fn SectionHead(title: String, on_add: EventHandler<()>) -> Element {
    rsx! {
        div { class: "flex items-center justify-between",
            h3 { class: "text-sm font-semibold text-ink", {title} }
            button {
                class: BTN_SECONDARY_SM,
                r#type: "button",
                onclick: move |_| on_add.call(()),
                {t!("common-add")}
            }
        }
    }
}

#[component]
fn RemoveButton(on_remove: EventHandler<()>) -> Element {
    rsx! {
        button {
            class: BTN_GHOST,
            r#type: "button",
            onclick: move |_| on_remove.call(()),
            {t!("agents-edit-remove")}
        }
    }
}

/// Name/value rows; with `generated`, a row may ask for a generated password (D717).
#[component]
pub(in crate::pages::hosted_agents) fn KvList(
    rows: Vec<(String, String)>,
    generated: bool,
    on_change: EventHandler<Vec<(String, String)>>,
) -> Element {
    let add = rows.clone();
    rsx! {
        div { class: "space-y-2",
            for (i, (k, value)) in rows.iter().cloned().enumerate() {
                KvRow {
                    key: "{i}",
                    name: k,
                    value,
                    generated,
                    on_change: {
                        let rows = rows.clone();
                        move |pair: (String, String)| {
                            let mut next = rows.clone();
                            next[i] = pair;
                            on_change.call(next);
                        }
                    },
                    on_remove: {
                        let rows = rows.clone();
                        move |_| {
                            let mut next = rows.clone();
                            next.remove(i);
                            on_change.call(next);
                        }
                    },
                }
            }
            button {
                class: BTN_SECONDARY_SM,
                r#type: "button",
                onclick: move |_| {
                    let mut next = add.clone();
                    next.push((String::new(), String::new()));
                    on_change.call(next);
                },
                {t!("common-add")}
            }
        }
    }
}

#[component]
fn KvRow(
    name: String,
    value: String,
    generated: bool,
    on_change: EventHandler<(String, String)>,
    on_remove: EventHandler<()>,
) -> Element {
    let is_generated = value == GENERATED;
    let (n1, n2, n3, v1, v2) = (
        name.clone(),
        name.clone(),
        name.clone(),
        value.clone(),
        value.clone(),
    );
    rsx! {
        div { class: "flex flex-wrap items-center gap-2",
            input {
                class: "{INPUT} font-mono text-xs flex-1 min-w-32",
                aria_label: t!("agents-edit-key").to_string(),
                placeholder: t!("agents-edit-key").to_string(),
                value: "{n1}",
                oninput: move |e| on_change.call((e.value(), v1.clone())),
            }
            input {
                class: "{INPUT} font-mono text-xs flex-1 min-w-32",
                aria_label: t!("agents-edit-value").to_string(),
                placeholder: t!("agents-edit-value").to_string(),
                disabled: is_generated,
                value: "{v2}",
                oninput: move |e| on_change.call((n2.clone(), e.value())),
            }
            if generated {
                label { class: "flex items-center gap-1 text-xs text-ink",
                    input {
                        r#type: "checkbox",
                        checked: is_generated,
                        onchange: move |e| {
                            let value = if e.checked() { GENERATED.to_string() } else { String::new() };
                            on_change.call((n3.clone(), value));
                        },
                    }
                    {t!("agents-edit-generated")}
                }
            }
            RemoveButton { on_remove }
        }
    }
}

#[component]
pub(super) fn OutputsSection(draft: Signal<Draft>) -> Element {
    let mut draft = draft;
    let outputs = draft().outputs;
    rsx! {
        div { class: "space-y-2",
            SectionHead {
                title: t!("agents-edit-outputs").to_string(),
                on_add: move |_| {
                    draft
                        .write()
                        .outputs
                        .push(ArtifactOutput {
                            name: String::new(),
                            required: true,
                        })
                },
            }
            for (i, o) in outputs.into_iter().enumerate() {
                div { key: "{i}", class: "flex flex-wrap items-center gap-2",
                    input {
                        class: "{INPUT} font-mono text-xs flex-1 min-w-32",
                        aria_label: t!("agents-edit-output-name").to_string(),
                        placeholder: t!("agents-edit-output-name").to_string(),
                        value: "{o.name}",
                        oninput: move |e| draft.write().outputs[i].name = e.value(),
                    }
                    label { class: "flex items-center gap-1 text-xs text-ink",
                        input {
                            r#type: "checkbox",
                            checked: o.required,
                            onchange: move |e| draft.write().outputs[i].required = e.checked(),
                        }
                        {t!("agents-edit-output-required")}
                    }
                    RemoveButton {
                        on_remove: move |_| {
                            draft.write().outputs.remove(i);
                        },
                    }
                }
            }
        }
    }
}

fn secret_draft(id: &Option<String>) -> SecretDraft {
    match id.as_deref().and_then(|s| Uuid::parse_str(s).ok()) {
        Some(secret_id) => SecretDraft::Keep(SecretFieldView {
            secret_id,
            name: String::new(),
        }),
        None => SecretDraft::Empty,
    }
}

fn secret_id(d: &SecretDraft) -> Option<String> {
    match d {
        SecretDraft::Keep(v) | SecretDraft::Pick(v) => Some(v.secret_id.to_string()),
        _ => None,
    }
}

#[component]
pub(super) fn ReposSection(
    draft: Signal<Draft>,
    panel: Signal<Option<Panel>>,
    can_write: bool,
) -> Element {
    let mut draft = draft;
    let mut panel = panel;
    let repos = draft().repos;
    rsx! {
        if !repos.is_empty() {
            div { class: LINES,
                for (i, repo) in repos.into_iter().enumerate() {
                    OpenLine {
                        key: "{i}",
                        title:
                        if repo.url.is_empty() {
                            t!("agents-edit-repo-new").to_string()
                        } else {
                            repo_name(&repo.url)
                        },
                        detail: format!("{} → /workspace/{}", repo.git_ref, repo.path),
                        active: panel() == Some(Panel::Repo(i)),
                        on_open: move |_| panel.set(Some(Panel::Repo(i))),
                    }
                }
            }
        }
        if can_write {
            button {
                class: BTN_SECONDARY_SM,
                r#type: "button",
                onclick: move |_| {
                    draft
                        .write()
                        .repos
                        .push(RunRepo {
                            url: String::new(),
                            git_ref: "main".into(),
                            path: String::new(),
                            secret_id: None,
                            push_secret_id: None,
                        });
                    let last = draft.peek().repos.len() - 1;
                    panel.set(Some(Panel::Repo(last)));
                },
                {t!("agents-edit-repo-add")}
            }
        }
    }
}

/// One repository; its two tokens are picked from the vault, never typed (D714, D775).
#[component]
pub(super) fn RepoDrawer(
    draft: Signal<Draft>,
    index: usize,
    can_write: bool,
    on_close: EventHandler<()>,
) -> Element {
    let mut draft = draft;
    let i = index;
    let repo = draft().repos.get(i).cloned();
    let (read_id, push_id) = repo
        .as_ref()
        .map(|r| (r.secret_id.clone(), r.push_secret_id.clone()))
        .unwrap_or_default();
    let mut read = use_signal(|| secret_draft(&read_id));
    let mut push = use_signal(|| secret_draft(&push_id));
    // A record replaced from outside (another version opened): adopt its tokens.
    use_effect(use_reactive!(|read_id, push_id| {
        if secret_id(&read.peek()) != read_id {
            read.set(secret_draft(&read_id));
        }
        if secret_id(&push.peek()) != push_id {
            push.set(secret_draft(&push_id));
        }
    }));
    // A token picked here goes to the record.
    use_effect(move || {
        let (r, p) = (secret_id(&read()), secret_id(&push()));
        let same = draft
            .peek()
            .repos
            .get(i)
            .is_none_or(|x| x.secret_id == r && x.push_secret_id == p);
        if !same {
            if let Some(x) = draft.write().repos.get_mut(i) {
                x.secret_id = r;
                x.push_secret_id = p;
            }
        }
    });
    let Some(repo) = repo else {
        return rsx! {};
    };
    let mut edit = move |change: &dyn Fn(&mut RunRepo)| {
        if let Some(r) = draft.write().repos.get_mut(i) {
            change(r);
        }
    };
    rsx! {
        SideDrawer {
            title:
            if repo.url.is_empty() {
                t!("agents-edit-repo-new").to_string()
            } else {
                repo_name(&repo.url)
            },
            on_close,
            footer: can_write.then(|| rsx! {
                RemoveButton {
                    on_remove: move |_| {
                        on_close.call(());
                        draft.write().repos.remove(i);
                    },
                }
            }),
            fieldset { class: "min-w-0 space-y-4 p-4", disabled: !can_write,
                div {
                    label { r#for: "agent-repo-url", class: FIELD_LABEL, {t!("agents-edit-repo-url")} }
                    input {
                        id: "agent-repo-url",
                        class: "{INPUT} font-mono text-xs",
                        placeholder: "https://github.com/owner/repo.git",
                        value: "{repo.url}",
                        oninput: move |e| edit(&|r| r.url = e.value()),
                    }
                }
                div {
                    label { r#for: "agent-repo-ref", class: FIELD_LABEL, {t!("agents-edit-repo-ref")} }
                    input {
                        id: "agent-repo-ref",
                        class: "{INPUT} font-mono text-xs",
                        value: "{repo.git_ref}",
                        oninput: move |e| edit(&|r| r.git_ref = e.value()),
                    }
                }
                div {
                    label { r#for: "agent-repo-path", class: FIELD_LABEL,
                        {t!("agents-edit-repo-path")}
                    }
                    input {
                        id: "agent-repo-path",
                        class: "{INPUT} font-mono text-xs",
                        value: "{repo.path}",
                        oninput: move |e| edit(&|r| r.path = e.value()),
                    }
                }
                SecretField {
                    label: t!("agents-edit-repo-read").to_string(),
                    draft: read,
                    can_manage: can_write,
                    pick_only: true,
                }
                div {
                    SecretField {
                        label: t!("agents-edit-repo-push").to_string(),
                        draft: push,
                        can_manage: can_write,
                        pick_only: true,
                    }
                    p { class: "text-xs text-slate mt-1", {t!("agents-edit-repo-push-hint")} }
                }
            }
        }
    }
}

#[component]
pub(super) fn ServicesSection(
    draft: Signal<Draft>,
    panel: Signal<Option<Panel>>,
    can_write: bool,
) -> Element {
    let mut draft = draft;
    let mut panel = panel;
    let services = draft().services;
    rsx! {
        if !services.is_empty() {
            div { class: LINES,
                for (i, s) in services.into_iter().enumerate() {
                    OpenLine {
                        key: "{i}",
                        title:
                        if s.name.is_empty() {
                            t!("agents-edit-service-new").to_string()
                        } else {
                            s.name.clone()
                        },
                        detail: s.image.clone(),
                        active: panel() == Some(Panel::Service(i)),
                        on_open: move |_| panel.set(Some(Panel::Service(i))),
                    }
                }
            }
        }
        if can_write {
            button {
                class: BTN_SECONDARY_SM,
                r#type: "button",
                onclick: move |_| {
                    draft.write().services.push(ServiceDraft::default());
                    let last = draft.peek().services.len() - 1;
                    panel.set(Some(Panel::Service(last)));
                },
                {t!("agents-edit-service-add")}
            }
        }
    }
}

#[component]
pub(super) fn ServiceDrawer(
    draft: Signal<Draft>,
    index: usize,
    can_write: bool,
    on_close: EventHandler<()>,
) -> Element {
    let mut draft = draft;
    let i = index;
    let Some(service) = draft().services.get(i).cloned() else {
        return rsx! {};
    };
    let mut edit = move |change: &dyn Fn(&mut ServiceDraft)| {
        if let Some(s) = draft.write().services.get_mut(i) {
            change(s);
        }
    };
    rsx! {
        SideDrawer {
            title:
            if service.name.is_empty() {
                t!("agents-edit-service-new").to_string()
            } else {
                service.name.clone()
            },
            on_close,
            footer: can_write.then(|| rsx! {
                RemoveButton {
                    on_remove: move |_| {
                        on_close.call(());
                        draft.write().services.remove(i);
                    },
                }
            }),
            fieldset { class: "min-w-0 space-y-4 p-4", disabled: !can_write,
                div {
                    label { r#for: "agent-service-name", class: FIELD_LABEL,
                        {t!("agents-edit-service-name")}
                    }
                    input {
                        id: "agent-service-name",
                        class: "{INPUT} font-mono text-xs",
                        value: "{service.name}",
                        oninput: move |e| edit(&|s| s.name = e.value()),
                    }
                }
                div {
                    label { r#for: "agent-service-image", class: FIELD_LABEL,
                        {t!("agents-edit-service-image")}
                    }
                    input {
                        id: "agent-service-image",
                        class: "{INPUT} font-mono text-xs",
                        placeholder: "postgres@sha256:…",
                        value: "{service.image}",
                        oninput: move |e| edit(&|s| s.image = e.value()),
                    }
                }
                div {
                    h4 { class: FIELD_LABEL, {t!("agents-edit-service-env")} }
                    KvList {
                        rows: service.env.clone(),
                        generated: true,
                        on_change: move |rows: Vec<(String, String)>| edit(&|s| s.env = rows.clone()),
                    }
                }
                div {
                    label { r#for: "agent-service-ready", class: FIELD_LABEL,
                        {t!("agents-edit-service-ready")}
                    }
                    textarea {
                        id: "agent-service-ready",
                        class: "{INPUT} font-mono text-xs h-20",
                        spellcheck: "false",
                        value: "{service.ready}",
                        oninput: move |e| edit(&|s| s.ready = e.value()),
                    }
                    p { class: "text-xs text-slate mt-1", {t!("agents-edit-service-ready-hint")} }
                }
                div {
                    label { r#for: "agent-service-data", class: FIELD_LABEL,
                        {t!("agents-edit-service-data")}
                    }
                    input {
                        id: "agent-service-data",
                        class: "{INPUT} font-mono text-xs",
                        value: "{service.data_paths}",
                        oninput: move |e| edit(&|s| s.data_paths = e.value()),
                    }
                }
            }
        }
    }
}

#[component]
pub(super) fn CachesSection(draft: Signal<Draft>) -> Element {
    let mut draft = draft;
    let caches = draft().caches;
    rsx! {
        div { class: "space-y-2",
            for (i, c) in caches.into_iter().enumerate() {
                div { key: "{i}", class: "flex flex-wrap items-center gap-2",
                    input {
                        class: "{INPUT} font-mono text-xs flex-1 min-w-24",
                        aria_label: t!("agents-edit-cache-name").to_string(),
                        placeholder: t!("agents-edit-cache-name").to_string(),
                        value: "{c.name}",
                        oninput: move |e| draft.write().caches[i].name = e.value(),
                    }
                    input {
                        class: "{INPUT} font-mono text-xs flex-1 min-w-32",
                        aria_label: t!("agents-edit-cache-path").to_string(),
                        placeholder: t!("agents-edit-cache-path").to_string(),
                        value: "{c.path}",
                        oninput: move |e| draft.write().caches[i].path = e.value(),
                    }
                    input {
                        class: "{INPUT} font-mono text-xs flex-1 min-w-32",
                        aria_label: t!("agents-edit-cache-keys").to_string(),
                        placeholder: t!("agents-edit-cache-keys").to_string(),
                        value: "{c.key_files}",
                        oninput: move |e| draft.write().caches[i].key_files = e.value(),
                    }
                    RemoveButton {
                        on_remove: move |_| {
                            draft.write().caches.remove(i);
                        },
                    }
                }
            }
            button {
                class: BTN_SECONDARY_SM,
                r#type: "button",
                onclick: move |_| draft.write().caches.push(CacheDraft::default()),
                {t!("common-add")}
            }
        }
    }
}

/// Skills the record pins, each at an activated version (D711, D773): added, moved to the
/// active version and removed here. The agent keeps its version until a person changes it.
#[component]
pub(super) fn SkillsSection(draft: Signal<Draft>) -> Element {
    let mut draft = draft;
    let skills = use_instructions(InstructionKind::Skill);
    let pins = draft().skills;
    // Only an activated text can be pinned.
    let free: Vec<(String, String, i32)> = skills
        .iter()
        .filter(|s| pins.iter().all(|p| p.skill_id != s.id))
        .filter_map(|s| Some((s.id.clone(), s.name.clone(), s.active_number?)))
        .collect();
    let options = free.clone();
    let shown: Vec<_> = pins
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let skill = skills.iter().find(|s| s.id == p.skill_id);
            let name = skill.map_or(p.skill_id.clone(), |s| s.name.clone());
            let description = skill.map(|s| s.description.clone()).unwrap_or_default();
            let newer = skill
                .and_then(|s| s.active_number)
                .filter(|n| *n != p.version);
            (i, p.skill_id.clone(), name, description, p.version, newer)
        })
        .collect();
    rsx! {
        if shown.is_empty() {
            p { class: "text-sm text-slate", {t!("agents-edit-skills-none")} }
        } else {
            ul { class: LINES,
                for (i, id, name, description, version, newer) in shown {
                    li {
                        key: "{id}",
                        class: "flex flex-wrap items-center gap-x-3 gap-y-1 px-3 py-2",
                        div { class: "min-w-0 flex-1 basis-48",
                            Link {
                                class: "font-mono text-sm text-ink hover:underline",
                                to: crate::app::Route::Skills {
                                    id: id.clone(),
                                },
                                {name}
                            }
                            span { class: "ml-2 text-xs text-slate", "v{version}" }
                            if !description.is_empty() {
                                p { class: "text-xs text-slate", {description} }
                            }
                        }
                        if let Some(n) = newer {
                            button {
                                class: BTN_SECONDARY_SM,
                                r#type: "button",
                                onclick: move |_| draft.write().skills[i].version = n,
                                {t!("agents-edit-skill-move", v : n)}
                            }
                        }
                        RemoveButton {
                            on_remove: move |_| {
                                draft.write().skills.remove(i);
                            },
                        }
                    }
                }
            }
        }
        if !options.is_empty() {
            // Remounted after each pick, so that it shows its invitation again.
            select {
                key: "{pins.len()}",
                class: INPUT.replacen("w-full", "w-auto max-w-full", 1),
                aria_label: t!("agents-edit-skill-add").to_string(),
                onchange: move |e| {
                    if let Some((skill_id, _, version)) = free
                        .iter()
                        .find(|(id, _, _)| *id == e.value())
                    {
                        draft
                            .write()
                            .skills
                            .push(SkillPin {
                                skill_id: skill_id.clone(),
                                version: *version,
                            });
                    }
                },
                option { value: "", {t!("agents-edit-skill-add")} }
                for (id, name, version) in options {
                    option { key: "{id}", value: "{id}", "{name} v{version}" }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::repo_name;

    #[test]
    fn a_repository_is_named_by_its_path() {
        assert_eq!(repo_name("https://github.com/acme/app.git"), "acme/app");
        assert_eq!(repo_name("https://git.example.com/a/b/c"), "a/b/c");
        assert_eq!(repo_name("acme"), "acme");
    }
}
