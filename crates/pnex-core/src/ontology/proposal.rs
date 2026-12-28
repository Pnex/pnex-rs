//! Proposals (proposals.md D371–D377): a write the platform may not make
//! on its own because it is not sure it is true (a group link from a
//! community source, a website candidate, an extraction by a model). It
//! waits in one inbox; a human accepts it (written through the shared
//! services, provenance `proposal:<id>`) or rejects it, and a rejected
//! fingerprint is never proposed again.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::api::ObjectRef;

/// What a proposal would write (closed list).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum ProposalKind {
    ObjectCreate,
    ObjectUpdate,
    LinkCreate,
    LinkUpdate,
    LinkClose,
    /// An event of an investigation case, from a detector on the members'
    /// tracks (P3): `target_id` is the case, `values.key` the detection. Without a
    /// `target_id`, `values.new_case` is true and accepting opens the case first (D1399).
    CaseEvent,
    /// A voice recognized on a media (media.md D275), listed in the
    /// inbox but decided on the media review, where it can be heard and its
    /// span moved: never written to the proposals table.
    VoiceSpan,
    /// Erase the personal data of `target_id` (crm.md D445): proposed by
    /// the retention queue, `values.last_activity` its last activity.
    /// Accepted by a human only, never by an org rule.
    ObjectErase,
    /// A write tool call of an internal agent (D785): `type_key` is the tool, `values`
    /// holds `tool`, `arguments` and `run_id`. Accepting runs those exact arguments with
    /// the deciding person's rights; never accepted by an org rule.
    ToolCall,
    /// Mark a table found holding personal data (governance.md D804): `target_id` is
    /// the dataset, `values` hold `column`, `category`, `share` and `marking`. Accepted
    /// by a person with `governance:write`, never by an org rule.
    DatasetMark,
    /// A draft of a skill an agent wrote from the revisions people made (proposals.md
    /// D1138): `target_id` is the skill, `values` hold `instruction_id`, `instruction_name`, `number`,
    /// `base_number`, `diff`, `rules` and `replay`. Accepting activates the draft, with
    /// `instructions:write`; rejecting needs a reason. Never accepted by an org rule.
    InstructionVersion,
    /// A read of a private source whose policy wants an approval (it-operations.md D1336):
    /// `target_id` is the case, `type_key` the read, `values` hold `environment`,
    /// `outpost_id`, `version` and `params`. Accepting queues it unchanged, with
    /// `outposts:run`; never accepted by an org rule.
    OutpostRead,
    /// Manifests a service account wants applied (api.md D1355): `values` hold the
    /// `objects` concerned and their `count`, the differences are on the launch.
    /// Accepting applies them all with the rights of who decides.
    ManifestApply,
    /// The source of a detection rule changed it, or took it away (detection-rules.md
    /// D1471): `target_id` is the rule, `values` hold `rule_id`, `rule`, `repository`, `version`,
    /// `path`, `change` (`text` or `gone`), `from`, `to`, `modified` and `diff`. Accepted
    /// by a person with `detections:write`, never by an org rule.
    DetectionRuleUpdate,
    /// A machine proposes an exception to a detection rule, from findings people rejected
    /// (detection-rules.md D1466): `target_id` is the rule, `values` hold `rule_id`, `rule`,
    /// `exception`, `rejected` and `diff`. The test cases of the rule proved it; a person
    /// with `detections:write` accepts it.
    DetectionException,
    /// An action with declared writes a machine wants run (ontology-evolution.md D1438): `target_id`
    /// is the object, `values` hold `action`, `params` and `definition` (digest of the
    /// action read). Accepting runs the whole action with the rights of the person who
    /// decides; never accepted by an org rule.
    ActionRun,
    /// A change of an object type a machine wants (ontology-evolution.md D1510): `type_key` is the
    /// type, `values` hold `def`, `conversions` and `plan` (fingerprint read by who asked).
    /// The plan is computed again when a person with `ontology.schema:write` decides; never
    /// accepted by an org rule.
    TypeChange,
    /// Merge a scenario (ontology-evolution.md D1448): `target_id` is the scenario, `values.steps`
    /// its number of actions. Accepting replays them all in one transaction with the
    /// rights of the person who decides; never accepted by an org rule.
    ScenarioMerge,
    /// A change of a definition in a branch (ontology-evolution.md D1449): `target_id` is the
    /// branch, `type_key` the type, link type, flow or application changed, `values` hold
    /// `kind`, `def` and `branch`. Accepting approves it alone; the merge of the branch applies
    /// every change, by a person, never by an org rule.
    BranchChange,
    /// A write of a branch flow tried in a scenario (ontology-evolution.md D1449): a `draft`
    /// step of the scenario, `values` hold `node` (`object_upsert` or `link_upsert`) and the
    /// node's `request`. The scenario replays it; only its merge writes it.
    FlowWrite,
    /// A person the directory of the org adds (iam.md D1575): `target_id` is the directory
    /// user, `values` hold `directory_user`, `user_name` and `display_name`. Accepted by a person with
    /// `orgs.members:write`, never by an org rule.
    MemberAdd,
}

impl ProposalKind {
    pub const ALL: [Self; 21] = [
        Self::ObjectCreate,
        Self::ObjectUpdate,
        Self::LinkCreate,
        Self::LinkUpdate,
        Self::LinkClose,
        Self::CaseEvent,
        Self::VoiceSpan,
        Self::ObjectErase,
        Self::ToolCall,
        Self::DatasetMark,
        Self::InstructionVersion,
        Self::OutpostRead,
        Self::ManifestApply,
        Self::DetectionRuleUpdate,
        Self::DetectionException,
        Self::ActionRun,
        Self::TypeChange,
        Self::ScenarioMerge,
        Self::BranchChange,
        Self::FlowWrite,
        Self::MemberAdd,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ObjectCreate => "object_create",
            Self::ObjectUpdate => "object_update",
            Self::LinkCreate => "link_create",
            Self::LinkUpdate => "link_update",
            Self::LinkClose => "link_close",
            Self::CaseEvent => "case_event",
            Self::VoiceSpan => "voice_span",
            Self::ObjectErase => "object_erase",
            Self::ToolCall => "tool_call",
            Self::DatasetMark => "dataset_mark",
            Self::InstructionVersion => "instruction_version",
            Self::OutpostRead => "outpost_read",
            Self::ManifestApply => "manifest_apply",
            Self::DetectionRuleUpdate => "detection_rule_update",
            Self::DetectionException => "detection_exception",
            Self::ActionRun => "action_run",
            Self::TypeChange => "type_change",
            Self::ScenarioMerge => "scenario_merge",
            Self::BranchChange => "branch_change",
            Self::FlowWrite => "flow_write",
            Self::MemberAdd => "member_add",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.as_str() == s)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum ProposalStatus {
    #[default]
    Proposed,
    Accepted,
    Rejected,
    /// A newer proposal for the same target replaced it before a decision.
    Superseded,
    /// Its `expires_at` passed without a decision (D1063). Unlike a rejection, the
    /// same value may be proposed again.
    Expired,
    /// A step of a scenario not merged yet (D1448), or a change of a branch still open
    /// (D1449): never in the inbox, never decided alone.
    Draft,
}

impl ProposalStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Proposed => "proposed",
            Self::Accepted => "accepted",
            Self::Rejected => "rejected",
            Self::Superseded => "superseded",
            Self::Expired => "expired",
            Self::Draft => "draft",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        [
            Self::Proposed,
            Self::Accepted,
            Self::Rejected,
            Self::Superseded,
            Self::Expired,
            Self::Draft,
        ]
        .into_iter()
        .find(|k| k.as_str() == s)
    }
}

/// What a producer proposes (server side: imports, flow nodes, detectors).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ProposalInput {
    pub kind: Option<ProposalKind>,
    /// Object type (object_create), or link type (link_*).
    pub type_key: String,
    /// The object updated (object_update) or the link (link_update, link_close).
    pub target_id: Option<String>,
    /// Ends of a link_create; with `link_type`, the object an object_create
    /// is linked to on acceptance (D843).
    pub source_id: Option<String>,
    pub link_target_id: Option<String>,
    /// object_create only: link type from the new object to `link_target_id`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link_type: Option<String>,
    /// Title of an object_create (or a new title).
    pub title: Option<String>,
    /// Properties (objects) or attributes (links) proposed.
    pub values: Map<String, Value>,
    /// Version of the object read (object_update).
    pub base_version: Option<i32>,
    /// Quotes, addresses, proof ids.
    pub evidence: Value,
    pub origin: String,
    /// 0..=100.
    pub confidence: Option<f64>,
    /// Who decides and by when (D1063); empty for the inbox alone.
    #[serde(default, skip_serializing_if = "Routing::is_empty")]
    pub routing: Routing,
}

/// Longest due or expiry delay a producer may set: one year.
pub const ROUTING_DELAY_MAX_S: i64 = 366 * 24 * 3_600;

/// Who a proposal is addressed to (D1063): a person, a team or a role of the org.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Assignee {
    pub kind: AssigneeKind,
    /// User id (as text), team UUID or role key.
    #[serde(rename = "ref")]
    pub reference: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum AssigneeKind {
    User,
    Team,
    Role,
    /// A validator agent (D563): an approval step of a `tool_call`, an
    /// `outpost_read` or a `manifest_apply` only, never an assignee.
    Agent,
}

impl AssigneeKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Team => "team",
            Self::Role => "role",
            Self::Agent => "agent",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        [Self::User, Self::Team, Self::Role, Self::Agent]
            .into_iter()
            .find(|k| k.as_str() == s)
    }
}

/// What a producer says about who decides and by when (D1063). Delays count from
/// the proposal's creation.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Routing {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignee: Option<Assignee>,
    /// Seconds until the decision is due.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due_in_s: Option<i64>,
    /// Seconds until a reminder goes to the assignee; before `due_in_s`, which it needs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remind_in_s: Option<i64>,
    /// Seconds until the proposal expires without a decision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_in_s: Option<i64>,
    /// Who takes over once the due date passes; needs `due_in_s`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub escalate_to: Option<Assignee>,
    /// Approval steps, in order (D1064); empty: one person with the right decides.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub approval: Vec<ApprovalStep>,
}

/// Most approval steps of one proposal, and most approvals one step asks for.
pub const APPROVAL_STEPS_MAX: usize = 5;
pub const APPROVAL_COUNT_MAX: u32 = 10;

/// One approval step (D1064): `count` distinct approvals from `who`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ApprovalStep {
    pub who: Assignee,
    #[serde(default = "one")]
    pub count: u32,
}

fn one() -> u32 {
    1
}

impl Routing {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// The field at fault, if any: delays in range, a reminder before the due date,
    /// expiry not before the due date, an escalation only with a due date.
    pub fn check(&self) -> Option<&'static str> {
        let in_range = |d: Option<i64>| d.is_none_or(|d| d > 0 && d <= ROUTING_DELAY_MAX_S);
        if !in_range(self.due_in_s) {
            return Some("due_in_s");
        }
        if !in_range(self.expires_in_s) {
            return Some("expires_in_s");
        }
        if !in_range(self.remind_in_s)
            || self
                .remind_in_s
                .is_some_and(|r| self.due_in_s.is_none_or(|d| r >= d))
        {
            return Some("remind_in_s");
        }
        if let (Some(d), Some(e)) = (self.due_in_s, self.expires_in_s) {
            if e < d {
                return Some("expires_in_s");
            }
        }
        if self.escalate_to.is_some() && self.due_in_s.is_none() {
            return Some("escalate_to");
        }
        let agent =
            |a: &Option<Assignee>| a.as_ref().is_some_and(|a| a.kind == AssigneeKind::Agent);
        if agent(&self.assignee) {
            return Some("assignee");
        }
        if agent(&self.escalate_to) {
            return Some("escalate_to");
        }
        // An agent step comes first only: the validator reads the request before any person.
        if self.approval.len() > APPROVAL_STEPS_MAX
            || self.approval.iter().enumerate().any(|(i, s)| {
                !(1..=APPROVAL_COUNT_MAX).contains(&s.count)
                    || (s.who.kind == AssigneeKind::Agent && (i > 0 || s.count != 1))
            })
        {
            return Some("approval");
        }
        None
    }
}

/// An assignee as the inbox shows it: its reference and its current name.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AssigneeView {
    pub kind: AssigneeKind,
    #[serde(rename = "ref")]
    pub reference: String,
    pub name: String,
}

/// `PATCH /proposals/{id}/routing`: hand an open proposal to someone else, or change
/// its dates. An absent field keeps its value.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RoutingUpdate {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignee: Option<Assignee>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub due_at: Option<String>,
}

/// Read model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ProposalView {
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub id: String,
    pub kind: ProposalKind,
    pub status: ProposalStatus,
    /// Object type or link type.
    pub type_key: String,
    /// The objects concerned (target, link ends), as of now.
    pub refs: Vec<ObjectRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[cfg_attr(feature = "openapi", schema(value_type = Object))]
    pub values: Map<String, Value>,
    #[cfg_attr(feature = "openapi", schema(value_type = Object))]
    pub evidence: Value,
    pub origin: String,
    /// Name of the flow, the agent or the person `origin` points to, while it exists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confidence: Option<f64>,
    /// Display name of who decided (never an identifier, R4).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub decided_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The object or link written on acceptance.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub applied: Option<String>,
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub created_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignee: Option<AssigneeView>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub due_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub expires_at: Option<String>,
    /// The due date passed and the proposal went to `escalate_to`.
    #[serde(default)]
    pub escalated: bool,
    /// Approval steps (D1064); empty when one decision is enough.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub approval: Vec<ApprovalStepView>,
    /// Approvals given so far, oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub approvals: Vec<ApprovalView>,
    /// Each value an object creation or update sets, with the value it replaces
    /// (ontology.md D1069).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changes: Vec<super::write_back::ValueChange>,
    /// Outside systems an open proposal will be written to once accepted (D1069).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub writes_to: Vec<String>,
    /// Writes to outside tools of an accepted proposal, with their state (D1069).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub write_backs: Vec<super::write_back::WriteBackView>,
}

/// A write that became a proposal: its transition asks for approvals (D1062).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ProposalFiled {
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub proposal_id: String,
}

/// An approval step as the inbox shows it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ApprovalStepView {
    pub who: AssigneeView,
    pub count: u32,
}

/// One approval given (D1064).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ApprovalView {
    /// Index of the step, from 0.
    pub step: u32,
    /// Display name of the member or agent (never an identifier, R4).
    pub by: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub at: String,
}

/// The step that waits for approvals: the first one with fewer approvals than it asks for.
/// `None` once every step has its approvals.
pub fn current_step(steps: &[ApprovalStep], given: &[u32]) -> Option<usize> {
    steps
        .iter()
        .enumerate()
        .find(|(i, s)| (given.iter().filter(|g| **g as usize == *i).count() as u32) < s.count)
        .map(|(i, _)| i)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum DecisionKind {
    Accept,
    Reject,
}

/// `POST /proposals/{id}/decision`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ProposalDecision {
    pub decision: DecisionKind,
    /// Why (kept with a rejection), at most 500 characters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Accept with these values instead of the proposed ones (Q-P5); the
    /// correction is kept on the decision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(value_type = Option<Object>))]
    pub values: Option<Map<String, Value>>,
    /// For `manifest_apply`, the `digest` of the differences that were read: accepting
    /// others is refused (`manifest-changed`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen: Option<String>,
}

pub const REASON_MAX: usize = 500;

/// The target of a proposal, independent of the values: two proposals of
/// one slot compete (the newer supersedes the older).
pub fn slot(p: &ProposalInput) -> Option<String> {
    let kind = p.kind?;
    let id = |o: &Option<String>| o.as_deref().unwrap_or_default().to_string();
    Some(match kind {
        ProposalKind::ObjectCreate => format!("{}|{}|{}", kind.as_str(), p.type_key, id(&p.title)),
        ProposalKind::ObjectUpdate
        | ProposalKind::LinkUpdate
        | ProposalKind::LinkClose
        | ProposalKind::ObjectErase
        // A newer draft of a skill supersedes the open one (D1138), a newer text of a
        // detection rule too.
        | ProposalKind::InstructionVersion
        | ProposalKind::DetectionRuleUpdate
        // One merge waits per scenario.
        | ProposalKind::ScenarioMerge => format!("{}|{}", kind.as_str(), id(&p.target_id)),
        ProposalKind::LinkCreate => format!(
            "{}|{}|{}|{}",
            kind.as_str(),
            p.type_key,
            id(&p.source_id),
            id(&p.link_target_id)
        ),
        // Not proposed through this table.
        ProposalKind::VoiceSpan => return None,
        // One proposal per column of a table.
        ProposalKind::DatasetMark => format!(
            "{}|{}|{}",
            kind.as_str(),
            id(&p.target_id),
            p.values
                .get("column")
                .and_then(Value::as_str)
                .unwrap_or_default()
        ),
        // Each call of a run stands alone: never in competition with another.
        ProposalKind::ToolCall => format!(
            "{}|{}|{}|{}",
            kind.as_str(),
            p.values
                .get("run_id")
                .and_then(Value::as_str)
                .unwrap_or_default(),
            p.type_key,
            crate::agents::canonical(p.values.get("arguments").unwrap_or(&Value::Null))
        ),
        // Each request stands alone: the caller's scope tells them apart.
        ProposalKind::OutpostRead | ProposalKind::ActionRun => {
            format!("{}|{}", kind.as_str(), id(&p.target_id))
        }
        ProposalKind::ManifestApply => format!("{}|{}", kind.as_str(), p.origin),
        // An addition is asked again when the directory re-activates the person (its origin).
        ProposalKind::MemberAdd => format!("{}|{}|{}", kind.as_str(), id(&p.target_id), p.origin),
        // Filed by `branches::change`, one per definition of a branch.
        ProposalKind::BranchChange => return None,
        // Filed by a flow trial, one per write, inside its scenario.
        ProposalKind::FlowWrite => return None,
        // The last change one caller asked of a type replaces the previous one.
        ProposalKind::TypeChange => format!("{}|{}|{}", kind.as_str(), p.type_key, p.origin),
        // The same exception is asked once; another one stands beside it.
        ProposalKind::DetectionException => format!(
            "{}|{}|{}",
            kind.as_str(),
            id(&p.target_id),
            crate::agents::canonical(p.values.get("exception").unwrap_or(&Value::Null))
        ),
        // One detection of one case: never in competition with another.
        ProposalKind::CaseEvent => format!(
            "{}|{}|{}",
            kind.as_str(),
            id(&p.target_id),
            p.values
                .get("key")
                .and_then(Value::as_str)
                .unwrap_or_default()
        ),
    })
}

/// Slot and values, canonical (keys sorted by `Map`), hashed by the server
/// into the fingerprint: a rejected fingerprint is never proposed again,
/// another value is a new proposal.
pub fn fingerprint_text(p: &ProposalInput) -> Option<String> {
    // A detection is identified by its key (detector, members, start), not
    // by its measures, which move with the window it was computed on.
    if p.kind == Some(ProposalKind::CaseEvent) {
        return slot(p);
    }
    let mut values = p.values.clone();
    values.remove("source");
    Some(format!("{}|{}", slot(p)?, Value::Object(values)))
}

#[cfg(test)]
mod tests {

    #[test]
    fn approval_steps_are_bounded_and_an_agent_comes_first() {
        let step = |kind, count| ApprovalStep {
            who: Assignee {
                kind,
                reference: "x".into(),
            },
            count,
        };
        let r = |approval| Routing {
            approval,
            ..Default::default()
        };
        assert_eq!(r(vec![step(AssigneeKind::Role, 2)]).check(), None);
        assert_eq!(
            r(vec![
                step(AssigneeKind::Agent, 1),
                step(AssigneeKind::Role, 1)
            ])
            .check(),
            None
        );
        assert_eq!(
            r(vec![step(AssigneeKind::Role, 0)]).check(),
            Some("approval")
        );
        assert_eq!(
            r(vec![step(AssigneeKind::Role, 11)]).check(),
            Some("approval")
        );
        assert_eq!(
            r(vec![
                step(AssigneeKind::Role, 1),
                step(AssigneeKind::Agent, 1)
            ])
            .check(),
            Some("approval")
        );
        assert_eq!(
            r(vec![step(AssigneeKind::Team, 1); 6]).check(),
            Some("approval")
        );
        let agent = Routing {
            assignee: Some(step(AssigneeKind::Agent, 1).who),
            ..Default::default()
        };
        assert_eq!(agent.check(), Some("assignee"));
    }

    #[test]
    fn the_current_step_is_the_first_one_short_of_approvals() {
        let step = |count| ApprovalStep {
            who: Assignee {
                kind: AssigneeKind::Role,
                reference: "member".into(),
            },
            count,
        };
        let steps = [step(2), step(1)];
        assert_eq!(current_step(&steps, &[]), Some(0));
        assert_eq!(current_step(&steps, &[0]), Some(0));
        assert_eq!(current_step(&steps, &[0, 0]), Some(1));
        assert_eq!(current_step(&steps, &[0, 0, 1]), None);
        assert_eq!(current_step(&[], &[]), None);
    }

    #[test]
    fn routing_delays_are_bounded_and_escalation_needs_a_due_date() {
        let team = Assignee {
            kind: AssigneeKind::Team,
            reference: "t".into(),
        };
        let ok = Routing {
            assignee: Some(team.clone()),
            due_in_s: Some(3_600),
            remind_in_s: Some(1_800),
            expires_in_s: Some(7_200),
            escalate_to: Some(team.clone()),
            approval: Vec::new(),
        };
        assert_eq!(ok.check(), None);
        // A reminder comes before the due date, never without one.
        for remind in [3_600, 7_000] {
            let late = Routing {
                remind_in_s: Some(remind),
                ..ok.clone()
            };
            assert_eq!(late.check(), Some("remind_in_s"));
        }
        let alone = Routing {
            remind_in_s: Some(60),
            ..Default::default()
        };
        assert_eq!(alone.check(), Some("remind_in_s"));
        assert!(Routing::default().is_empty());
        let bad = |r: Routing| r.check();
        assert_eq!(
            bad(Routing {
                due_in_s: Some(0),
                ..ok.clone()
            }),
            Some("due_in_s")
        );
        assert_eq!(
            bad(Routing {
                due_in_s: Some(ROUTING_DELAY_MAX_S + 1),
                ..ok.clone()
            }),
            Some("due_in_s")
        );
        assert_eq!(
            bad(Routing {
                expires_in_s: Some(60),
                ..ok.clone()
            }),
            Some("expires_in_s")
        );
        assert_eq!(
            bad(Routing {
                due_in_s: None,
                remind_in_s: None,
                expires_in_s: None,
                ..ok.clone()
            }),
            Some("escalate_to")
        );
        assert_eq!(AssigneeKind::parse("role"), Some(AssigneeKind::Role));
        assert_eq!(
            ProposalStatus::parse("expired"),
            Some(ProposalStatus::Expired)
        );
    }

    use super::*;
    use serde_json::json;

    fn link(target: &str, nature: &str) -> ProposalInput {
        ProposalInput {
            kind: Some(ProposalKind::LinkCreate),
            type_key: "subsidiary_of".into(),
            source_id: Some("a".into()),
            link_target_id: Some(target.into()),
            values: json!({"nature": nature, "source": "wikidata.org"})
                .as_object()
                .cloned()
                .unwrap(),
            ..Default::default()
        }
    }

    #[test]
    fn same_target_same_values_same_fingerprint() {
        let a = link("m", "wikidata");
        let mut b = link("m", "wikidata");
        b.values.insert("source".into(), json!("another run"));
        assert_eq!(
            fingerprint_text(&a),
            fingerprint_text(&b),
            "the source is provenance, not a value"
        );
        assert_ne!(
            fingerprint_text(&a),
            fingerprint_text(&link("other", "wikidata"))
        );
        assert_ne!(fingerprint_text(&a), fingerprint_text(&link("m", "saisie")));
        assert_eq!(slot(&a), slot(&link("m", "saisie")), "one slot, two values");
        assert!(fingerprint_text(&ProposalInput::default()).is_none());
    }

    #[test]
    fn an_erasure_comes_back_after_a_new_period_only() {
        let erase = |last: &str| ProposalInput {
            kind: Some(ProposalKind::ObjectErase),
            type_key: "person".into(),
            target_id: Some("p".into()),
            values: json!({"last_activity": last}).as_object().cloned().unwrap(),
            ..Default::default()
        };
        assert_eq!(
            fingerprint_text(&erase("2023-01-01")),
            fingerprint_text(&erase("2023-01-01"))
        );
        assert_ne!(
            fingerprint_text(&erase("2023-01-01")),
            fingerprint_text(&erase("2026-02-01"))
        );
        assert_eq!(slot(&erase("2023-01-01")), slot(&erase("2026-02-01")));
    }
}
