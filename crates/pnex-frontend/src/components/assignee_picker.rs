//! Who receives or decides a proposal (proposals.md D1063, D1064): a member, a team or a
//! role of the org, or a validator agent where the org sets who decides (D563). Shared by
//! the proposal reassignment and the settings of who decides.

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::agents::AgentLevel;
use pnex_core::ontology::proposal::{Assignee, AssigneeKind};

use crate::api;
use crate::components::ui::{FIELD_LABEL, INPUT};

/// Members, teams and roles of the current org: (reference, name).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AssigneeChoices {
    pub members: Vec<(String, String)>,
    pub teams: Vec<(String, String)>,
    pub roles: Vec<(String, String)>,
    /// Internal agents: the only ones that validate.
    pub agents: Vec<(String, String)>,
}

impl AssigneeChoices {
    pub fn options(&self, kind: AssigneeKind) -> &[(String, String)] {
        match kind {
            AssigneeKind::User => &self.members,
            AssigneeKind::Team => &self.teams,
            AssigneeKind::Role => &self.roles,
            AssigneeKind::Agent => &self.agents,
        }
    }

    /// The name shown for `who`, its reference when it left the org.
    pub fn name(&self, who: &Assignee) -> String {
        self.options(who.kind)
            .iter()
            .find(|(r, _)| *r == who.reference)
            .map_or_else(|| who.reference.clone(), |(_, n)| n.clone())
    }
}

/// Loads the choices once for every picker of a form.
pub fn use_assignee_choices() -> Resource<AssigneeChoices> {
    use_resource(move || async move {
        let members = match crate::state::org::current() {
            Some(id) => api::orgs::detail(id)
                .await
                .map(|d| {
                    d.members
                        .iter()
                        .map(|m| (m.user_id.to_string(), crate::pages::access::member_label(m)))
                        .collect()
                })
                .unwrap_or_default(),
            None => Vec::new(),
        };
        let teams = api::iam::teams()
            .await
            .map(|t| t.into_iter().map(|t| (t.id, t.name)).collect())
            .unwrap_or_default();
        let roles = api::iam::roles()
            .await
            .map(|r| {
                r.iter()
                    .map(|r| (r.key.clone(), crate::pages::access::role_label(r)))
                    .collect()
            })
            .unwrap_or_default();
        let agents = api::hosted_agents::agents_all()
            .await
            .map(|a| {
                a.into_iter()
                    .filter(|a| a.spec.level == AgentLevel::Internal)
                    .map(|a| (a.id, a.name))
                    .collect()
            })
            .unwrap_or_default();
        AssigneeChoices {
            members,
            teams,
            roles,
            agents,
        }
    })
}

const KINDS: [(AssigneeKind, &str); 3] = [
    (AssigneeKind::User, "proposals-assignee-user"),
    (AssigneeKind::Team, "proposals-assignee-team"),
    (AssigneeKind::Role, "proposals-assignee-role"),
];

/// Kind, then who. Changing the kind clears the choice.
#[component]
pub fn AssigneePicker(
    /// Prefix of the ids of both lists.
    id: String,
    /// Label of the list of names.
    label: String,
    choices: AssigneeChoices,
    value: Option<Assignee>,
    /// Offers the validator agents: for the first step of who decides only.
    #[props(default)]
    agents: bool,
    on_change: Callback<Option<Assignee>>,
) -> Element {
    let mut kind = use_signal(|| value.as_ref().map_or(AssigneeKind::User, |a| a.kind));
    let current = value
        .as_ref()
        .map(|a| a.reference.clone())
        .unwrap_or_default();
    let options = choices.options(kind()).to_vec();
    // A reference that left the org stays visible until it is replaced.
    let missing = !current.is_empty() && !options.iter().any(|(r, _)| *r == current);
    rsx! {
        div { class: "grid grid-cols-1 gap-3 sm:grid-cols-[10rem_minmax(0,1fr)]",
            div {
                label { class: FIELD_LABEL, r#for: "{id}-kind", {t!("proposals-assignee-kind")} }
                select {
                    id: "{id}-kind",
                    class: INPUT,
                    onchange: move |e| {
                        if let Some(k) = AssigneeKind::parse(&e.value()) {
                            kind.set(k);
                            on_change.call(None);
                        }
                    },
                    for (k, key) in KINDS {
                        option {
                            key: "{key}",
                            value: k.as_str(),
                            selected: kind() == k,
                            {t!(key)}
                        }
                    }
                    if agents || kind() == AssigneeKind::Agent {
                        option {
                            value: "agent",
                            selected: kind() == AssigneeKind::Agent,
                            {t!("agents-gate-validator")}
                        }
                    }
                }
            }
            div { class: "min-w-0",
                label { class: FIELD_LABEL, r#for: "{id}-who", "{label}" }
                select {
                    id: "{id}-who",
                    class: INPUT,
                    onchange: move |e| {
                        let reference = e.value();
                        on_change
                            .call(
                                (!reference.is_empty())
                                    .then(|| Assignee {
                                        kind: kind(),
                                        reference,
                                    }),
                            );
                    },
                    option { value: "", selected: current.is_empty(), {t!("proposals-assignee-pick")} }
                    if missing {
                        option { value: "{current}", selected: true, "{current}" }
                    }
                    for (r, name) in options {
                        option {
                            key: "{r}",
                            value: "{r}",
                            selected: current == r,
                            "{name}"
                        }
                    }
                }
            }
        }
    }
}
