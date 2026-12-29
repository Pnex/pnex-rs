//! Agent runs chained by flows (agents.md D713, D716, D718, D765–D768).
//!
//! A deployed flow starts a run with the `agent_run` node, which answers at once with the
//! run and chain ids; when a run ends, the backend publishes an [`AgentRunFinishedEvent`]
//! on the org channel where the `agent_run_finished` nodes listen. No flow waits in memory:
//! the state is in `agent_runs` and `agent_chains`. A chain shares one budget and holds one
//! subject at most.
//!
//! The same node plays a saved website rule instead of an agent (D786): its run belongs to
//! no chain, and its end carries the rule's outcome ([`RULE_PASSED`], [`RULE_FAILED`],
//! [`RULE_BROKE`]) and extracts.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ontology::flow::FlowNodeRef;

pub const RUNS_MAX_DEFAULT: i32 = 10;
pub const LLM_CALLS_MAX_DEFAULT: i32 = 500;
pub const ROUNDS_MAX_DEFAULT: i32 = 3;
const RUNS_CAP: i32 = 100;
const LLM_CALLS_CAP: i32 = 100_000;
const ROUNDS_CAP: i32 = 20;
/// Bytes of a subject key: `(repository, ticket)` or an object id.
pub const SUBJECT_MAX: usize = 200;

/// Ports of the `agent_run` node: started (or joined), refused.
pub const NODE_PORT_STARTED: usize = 0;
pub const NODE_PORT_REFUSED: usize = 1;
pub const NODE_PORT_COUNT: usize = 2;

/// Outcomes of a rule run started by a flow: it passed, failed again, or failed right
/// after a passing run (the site changed: wire that one to a notification).
pub const RULE_PASSED: &str = "passed";
pub const RULE_FAILED: &str = "failed";
pub const RULE_BROKE: &str = "broke";

fn runs_default() -> i32 {
    RUNS_MAX_DEFAULT
}
fn llm_calls_default() -> i32 {
    LLM_CALLS_MAX_DEFAULT
}
fn rounds_default() -> i32 {
    ROUNDS_MAX_DEFAULT
}

/// Bounds of a chain, set when it opens (D716). A round is one more run of an agent that
/// already ran in the chain, such as a fix after a review (D765).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ChainLimits {
    #[serde(default = "runs_default")]
    pub runs_max: i32,
    /// Model calls of all the runs of the chain together.
    #[serde(default = "llm_calls_default")]
    pub llm_calls_max: i32,
    #[serde(default = "rounds_default")]
    pub rounds_max: i32,
}

impl Default for ChainLimits {
    fn default() -> Self {
        Self {
            runs_max: RUNS_MAX_DEFAULT,
            llm_calls_max: LLM_CALLS_MAX_DEFAULT,
            rounds_max: ROUNDS_MAX_DEFAULT,
        }
    }
}

impl ChainLimits {
    /// `(field, token)` of the first bound out of range.
    pub fn error(&self) -> Option<(&'static str, &'static str)> {
        let out = |v: i32, cap: i32| !(1..=cap).contains(&v);
        if out(self.runs_max, RUNS_CAP) {
            return Some(("runs_max", "out_of_range"));
        }
        if out(self.llm_calls_max, LLM_CALLS_CAP) {
            return Some(("llm_calls_max", "out_of_range"));
        }
        if out(self.rounds_max, ROUNDS_CAP) {
            return Some(("rounds_max", "out_of_range"));
        }
        None
    }
}

/// A subject is a printable key of bounded length.
pub fn subject_is_valid(subject: &str) -> bool {
    !subject.trim().is_empty()
        && subject.len() <= SUBJECT_MAX
        && !subject.chars().any(char::is_control)
}

/// The ticket a chain works on, as its tracker (Jira, GitLab, GitHub…) names it (D1054).
/// The server writes `reference` into the branch and the merge request it opens, the way
/// each tracker ties them to the ticket.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct WorkTicket {
    /// As written in a commit or a merge request: `#3`, `PROJ-123`.
    #[serde(rename = "ref")]
    pub reference: String,
    #[serde(default)]
    pub title: String,
    /// The ticket's page: it identifies the ticket across trackers.
    pub url: String,
}

/// Longest ticket reference and title.
pub const TICKET_REF_MAX: usize = 64;
pub const TICKET_TITLE_MAX: usize = 300;

impl WorkTicket {
    /// `(field, token)` of the first problem.
    pub fn error(&self) -> Option<(&'static str, &'static str)> {
        let r = &self.reference;
        if r.is_empty()
            || r.len() > TICKET_REF_MAX
            || !r
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "#-_./".contains(c))
            || self.slug().is_empty()
        {
            return Some(("ticket.ref", "invalid"));
        }
        if self.title.chars().count() > TICKET_TITLE_MAX || self.title.chars().any(char::is_control)
        {
            return Some(("ticket.title", "invalid"));
        }
        let scheme = self.url.starts_with("https://") || self.url.starts_with("http://");
        if !scheme
            || self.url.len() > 600
            || self
                .url
                .chars()
                .any(|c| c.is_whitespace() || c.is_control())
        {
            return Some(("ticket.url", "invalid"));
        }
        None
    }

    /// The reference as a branch name part: `#3` → `3`, `PROJ-123` → `PROJ-123`.
    pub fn slug(&self) -> String {
        let s: String = self
            .reference
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' {
                    c
                } else {
                    '-'
                }
            })
            .collect();
        s.trim_matches('-').to_string()
    }
}

/// Closed set of chain states.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum ChainState {
    /// Takes runs while its budget lasts; holds its subject.
    Active,
    /// Closed by a person: no more runs, subject free.
    Closed,
}

impl ChainState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Closed => "closed",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        [Self::Active, Self::Closed]
            .into_iter()
            .find(|k| k.as_str() == s)
    }
}

/// Read model of a chain, with what it used.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AgentChain {
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub id: String,
    pub subject: Option<String>,
    pub state: ChainState,
    pub limits: ChainLimits,
    pub runs: i64,
    pub llm_calls: i64,
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub created_at: String,
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub closed_at: Option<String>,
}

/// Why a chain takes no more runs (`agent-chain-exhausted`, `args.reason`).
pub const EXHAUSTED_RUNS: &str = "runs";
pub const EXHAUSTED_ROUNDS: &str = "rounds";
pub const EXHAUSTED_LLM_CALLS: &str = "llm_calls";

fn bad(code: &'static str, message: &str) -> Option<(&'static str, String)> {
    Some((code, message.into()))
}

fn uuid_or_empty(s: &str) -> bool {
    s.is_empty() || uuid::Uuid::parse_str(s).is_ok()
}

/// Configuration of the `agent_run` node.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentRunNodeConfig {
    /// Agent of the org to run (UUID).
    #[serde(default)]
    pub agent_id: String,
    /// Or a saved website rule of the org to play (UUID, D786).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub recipe_id: String,
    /// Values of the rule's parameters; `msg.params` overrides them.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub params: BTreeMap<String, String>,
    /// Input name of the agent → dotted path in the message holding an artifact id,
    /// e.g. `"ticket": "payload.ticket"` or `"patch": "run.outputs.patch"`.
    #[serde(default)]
    pub inputs: BTreeMap<String, String>,
    /// Input name of the agent → dotted path in the message holding a text, e.g.
    /// `"ticket": "payload.description"`: the server keeps the text as the input artifact.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub texts: BTreeMap<String, String>,
    /// Values of the parameters the prompts of the agent leave open: `$msg.<path>`,
    /// `$today`, `$now` or a constant (ai-instructions.md D1174).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prompts: Vec<crate::ai_instructions::PromptValues>,
    /// Dotted path of the subject key in the message; empty = no subject (D718).
    #[serde(default)]
    pub subject_from: String,
    /// Dotted path of the ticket `{ref, title, url}` in the message (D1054); empty = none.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub ticket_from: String,
    /// Bounds of the chain this node opens when the message carries no `chain_id`.
    #[serde(default)]
    pub limits: ChainLimits,
    /// The only ontology types the run reads; empty = every type its rights allow
    /// (business-automation.md D1419).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub types: Vec<String>,
    /// The only action keys the run may ask for; empty = every action its rights allow
    /// (business-automation.md D1419).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<String>,
}

/// Most types in the scope of one `agent_run` node.
pub const SCOPE_TYPES_MAX: usize = 50;

fn path_is_valid(p: &str) -> bool {
    !p.is_empty()
        && p.len() <= 200
        && p.split('.').all(|s| {
            !s.is_empty()
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        })
}

impl AgentRunNodeConfig {
    /// Save validation: an empty node is a valid draft.
    pub fn check(&self) -> Option<(&'static str, String)> {
        if !uuid_or_empty(&self.agent_id) {
            return bad("agent_run_invalid", "the agent id is not a UUID");
        }
        if !uuid_or_empty(&self.recipe_id) {
            return bad("agent_run_invalid", "the rule id is not a UUID");
        }
        if !self.agent_id.is_empty() && !self.recipe_id.is_empty() {
            return bad("agent_run_invalid", "pick an agent or a rule, not both");
        }
        if self.params.len() > crate::site_recipe::PARAMS_MAX
            || self.params.iter().any(|(k, v)| {
                k.len() > crate::site_recipe::STRING_MAX
                    || v.chars().count() > crate::site_recipe::STRING_MAX
            })
        {
            return bad(
                "agent_run_invalid",
                "at most 10 parameters of 500 characters",
            );
        }
        for (name, path) in self.inputs.iter().chain(&self.texts) {
            if !crate::agent_runs::artifact_name_is_valid(name) || !path_is_valid(path) {
                return bad("agent_run_invalid", "invalid input name or message path");
            }
        }
        if self.types.len() > SCOPE_TYPES_MAX
            || !self
                .types
                .iter()
                .all(|t| crate::ontology::schema::valid_key(t))
        {
            return bad("agent_run_invalid", "at most 50 type keys in the scope");
        }
        if self.actions.len() > SCOPE_TYPES_MAX
            || !self
                .actions
                .iter()
                .all(|t| crate::ontology::schema::valid_key(t))
        {
            return bad("agent_run_invalid", "at most 50 action keys in the scope");
        }
        if self.texts.keys().any(|name| self.inputs.contains_key(name)) {
            return bad(
                "agent_run_invalid",
                "an input is an artifact id or a text, not both",
            );
        }
        if self.prompts.len() > crate::ai_instructions::PINS_MAX
            || self.prompts.iter().any(|p| {
                uuid::Uuid::parse_str(&p.prompt_id).is_err()
                    || p.params.len() > crate::named_query::PARAMS_MAX
                    || !p.params.keys().all(|k| crate::named_query::name_ok(k))
            })
        {
            return bad("agent_run_invalid", "invalid prompt values");
        }
        if !self.subject_from.is_empty() && !path_is_valid(&self.subject_from) {
            return bad("agent_run_invalid", "invalid subject path");
        }
        if !self.ticket_from.is_empty() && !path_is_valid(&self.ticket_from) {
            return bad("agent_run_invalid", "invalid ticket path");
        }
        if self.limits.error().is_some() {
            return bad("agent_run_invalid", "chain bounds out of range");
        }
        None
    }

    /// Deploy gate and runtime build: an agent is picked.
    pub fn check_deployable(&self) -> Option<(&'static str, String)> {
        if self.agent_id.is_empty() && self.recipe_id.is_empty() {
            return bad("agent_run_unset", "pick an agent or a website rule");
        }
        self.check()
    }
}

/// Configuration of the `agent_run_finished` node: which ended runs it emits.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentRunFinishedConfig {
    /// Runs of this agent only; empty = any agent.
    #[serde(default)]
    pub agent_id: String,
    /// Runs that belong to a chain only.
    #[serde(default)]
    pub chained_only: bool,
    /// Runs of this website rule only; empty = any (D786).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub recipe_id: String,
    /// Rule runs of this outcome only (`passed`, `failed`, `broke`); empty = any.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub outcome: String,
}

impl AgentRunFinishedConfig {
    pub fn check(&self) -> Option<(&'static str, String)> {
        if !uuid_or_empty(&self.agent_id) || !uuid_or_empty(&self.recipe_id) {
            return bad("agent_run_invalid", "the agent or rule id is not a UUID");
        }
        if !["", RULE_PASSED, RULE_FAILED, RULE_BROKE].contains(&self.outcome.as_str()) {
            return bad("agent_run_invalid", "unknown rule outcome");
        }
        None
    }
}

/// Pub/sub frame of one ended run, published once (D398 anti-storm).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentRunFinishedEvent {
    pub run_id: String,
    #[serde(default)]
    pub agent_id: Option<String>,
    #[serde(default)]
    pub chain_id: Option<String>,
    #[serde(default)]
    pub subject: Option<String>,
    /// Job state (`succeeded`, `failed`…), outcome and exit code as the runner reported.
    pub state: String,
    #[serde(default)]
    pub outcome: Option<String>,
    #[serde(default)]
    pub exit_code: Option<i32>,
    /// Why PneX failed it (`agent-run-output-missing`).
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub llm_calls: i32,
    /// Output name → id of the artifact it sent: the inputs of the next run (D729).
    /// For a rule run: extract name → its document of the media library (passed runs).
    #[serde(default)]
    pub outputs: BTreeMap<String, String>,
    /// The website rule a flow played (D786).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recipe_id: Option<String>,
    /// Extract name → text, for a rule run.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extracts: BTreeMap<String, String>,
    /// Output name → its text, for the outputs that are short UTF-8 text (D1053).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub texts: BTreeMap<String, String>,
    /// URLs of the merge requests the run opened, so a flow can tie them to its ticket.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub merge_requests: Vec<String>,
    /// The exposed flow, and its run, that started the agent run: only that flow hears the
    /// end, as a message of that run (business-automation.md D1419).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flow_id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flow_run_id: Option<String>,
    pub ts_ms: i64,
}

impl AgentRunFinishedEvent {
    /// [`Self::matches`] for a node of flow `flow_id`: the end of a run an exposed flow
    /// started goes to that flow alone, and to none once that run is purged.
    pub fn matches_in(&self, cfg: &AgentRunFinishedConfig, flow_id: i64) -> bool {
        let to = self
            .flow_id
            .map_or(self.flow_run_id.is_none(), |f| f == flow_id);
        to && self.matches(cfg)
    }

    pub fn matches(&self, cfg: &AgentRunFinishedConfig) -> bool {
        (cfg.agent_id.is_empty() || self.agent_id.as_deref() == Some(cfg.agent_id.as_str()))
            && (!cfg.chained_only || self.chain_id.is_some())
            && (cfg.recipe_id.is_empty()
                || self.recipe_id.as_deref() == Some(cfg.recipe_id.as_str()))
            && (cfg.outcome.is_empty() || self.outcome.as_deref() == Some(cfg.outcome.as_str()))
    }
}

/// `POST /internal/flow/agent-run`: the values the runtime read from the message. The
/// agent and the paths come from the deployed config, never from here.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentRunNodeRequest {
    pub node: FlowNodeRef,
    /// Input name → artifact id.
    #[serde(default)]
    pub inputs: BTreeMap<String, String>,
    /// Input name → text, kept as the input artifact by the server.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub texts: BTreeMap<String, String>,
    /// Values of the node's `prompts`, read from the message.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prompts: Vec<crate::ai_instructions::PromptValues>,
    /// `msg.chain_id`: the run joins that chain.
    #[serde(default)]
    pub chain_id: Option<String>,
    #[serde(default)]
    pub subject: Option<String>,
    /// The ticket at the node's `ticket_from`, as the message gave it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ticket: Option<serde_json::Value>,
    /// `msg.params`: values of a rule's parameters, over the node's.
    #[serde(default)]
    pub params: BTreeMap<String, String>,
}

/// Reply of `POST /internal/flow/agent-run`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct AgentRunNodeReply {
    pub port: usize,
    #[serde(default)]
    pub run_id: Option<String>,
    #[serde(default)]
    pub chain_id: Option<String>,
    /// The subject already had an active chain: no second run (D718).
    #[serde(default)]
    pub joined: bool,
    #[serde(default)]
    pub code: Option<String>,
    #[serde(default)]
    pub args: Value,
}

/// The value at a dotted path of a message, as a string.
/// Bytes of one text input of an `agent_run` node (a ticket, a review comment).
pub const TEXT_INPUT_MAX: usize = 64 * 1024;

pub fn msg_string(msg: &Value, path: &str) -> Option<String> {
    let v = path.split('.').try_fold(msg, |v, k| v.get(k))?;
    match v {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn node_configs_check_drafts_and_deploys() {
        let draft = AgentRunNodeConfig::default();
        assert!(draft.check().is_none());
        assert_eq!(draft.check_deployable().unwrap().0, "agent_run_unset");
        let mut cfg = AgentRunNodeConfig {
            agent_id: uuid::Uuid::nil().to_string(),
            inputs: BTreeMap::from([("ticket".into(), "payload.ticket".into())]),
            subject_from: "payload.subject".into(),
            limits: ChainLimits::default(),
            ..Default::default()
        };
        assert!(cfg.check_deployable().is_none());
        cfg.inputs.insert("bad/name".into(), "payload".into());
        assert_eq!(cfg.check().unwrap().0, "agent_run_invalid");
        cfg.inputs.remove("bad/name");
        cfg.texts
            .insert("spec".into(), "payload.description".into());
        assert!(cfg.check_deployable().is_none());
        cfg.texts
            .insert("ticket".into(), "payload.description".into());
        assert_eq!(cfg.check().unwrap().0, "agent_run_invalid");
        cfg.texts.clear();
        cfg.types = vec!["site".into()];
        assert!(cfg.check_deployable().is_none());
        cfg.types.push("Bad Key".into());
        assert_eq!(cfg.check().unwrap().0, "agent_run_invalid");
        cfg.types.clear();
        cfg.actions = vec!["start_maintenance".into()];
        assert!(cfg.check_deployable().is_none());
        cfg.actions.push("Bad Key".into());
        assert_eq!(cfg.check().unwrap().0, "agent_run_invalid");
        cfg.actions.clear();
        cfg.limits.rounds_max = 0;
        assert_eq!(cfg.check().unwrap().0, "agent_run_invalid");
        let finished = AgentRunFinishedConfig {
            agent_id: "x".into(),
            ..Default::default()
        };
        assert_eq!(finished.check().unwrap().0, "agent_run_invalid");
        let outcome = AgentRunFinishedConfig {
            outcome: "maybe".into(),
            ..Default::default()
        };
        assert_eq!(outcome.check().unwrap().0, "agent_run_invalid");
    }

    #[test]
    fn a_node_plays_an_agent_or_a_rule() {
        let rule = AgentRunNodeConfig {
            recipe_id: uuid::Uuid::nil().to_string(),
            params: BTreeMap::from([("code".into(), "RS0101".into())]),
            ..Default::default()
        };
        assert!(rule.check_deployable().is_none());
        let both = AgentRunNodeConfig {
            agent_id: uuid::Uuid::nil().to_string(),
            ..rule.clone()
        };
        assert_eq!(both.check().unwrap().0, "agent_run_invalid");
        let bad = AgentRunNodeConfig {
            recipe_id: "nope".into(),
            ..Default::default()
        };
        assert_eq!(bad.check().unwrap().0, "agent_run_invalid");
        let many = AgentRunNodeConfig {
            params: (0..11).map(|i| (i.to_string(), String::new())).collect(),
            ..rule
        };
        assert_eq!(many.check().unwrap().0, "agent_run_invalid");
    }

    #[test]
    fn tickets_check_their_reference_and_url() {
        let t = |r: &str, url: &str| WorkTicket {
            reference: r.into(),
            title: "Add search".into(),
            url: url.into(),
        };
        assert!(t("#3", "https://gitlab.test/demo/app/-/issues/3")
            .error()
            .is_none());
        assert_eq!(t("#3", "x").slug(), "3");
        assert_eq!(t("PROJ-123", "x").slug(), "PROJ-123");
        assert_eq!(t("demo/app#3", "x").slug(), "demo-app-3");
        assert_eq!(
            t("#", "https://a.test").error(),
            Some(("ticket.ref", "invalid"))
        );
        assert_eq!(
            t("a b", "https://a.test").error(),
            Some(("ticket.ref", "invalid"))
        );
        assert_eq!(
            t("#3", "javascript:x").error(),
            Some(("ticket.url", "invalid"))
        );
    }

    #[test]
    fn finished_events_match_agent_and_chain() {
        let ev = AgentRunFinishedEvent {
            flow_id: None,
            flow_run_id: None,
            run_id: "r".into(),
            agent_id: Some("a".into()),
            chain_id: None,
            subject: None,
            state: "succeeded".into(),
            outcome: None,
            exit_code: Some(0),
            error: None,
            llm_calls: 0,
            outputs: BTreeMap::new(),
            recipe_id: None,
            extracts: BTreeMap::new(),
            texts: BTreeMap::new(),
            merge_requests: Vec::new(),
            ts_ms: 0,
        };
        assert!(ev.matches(&AgentRunFinishedConfig::default()));
        let cfg = |agent: &str, chained_only| AgentRunFinishedConfig {
            agent_id: agent.into(),
            chained_only,
            ..Default::default()
        };
        assert!(ev.matches(&cfg("a", false)));
        assert!(!ev.matches(&cfg("b", false)));
        let mut exposed = ev.clone();
        exposed.flow_id = Some(7);
        assert!(exposed.matches_in(&cfg("a", false), 7));
        assert!(!exposed.matches_in(&cfg("a", false), 8));
        assert!(ev.matches_in(&cfg("a", false), 8));
        exposed.flow_id = None;
        exposed.flow_run_id = Some("r".into());
        assert!(!exposed.matches_in(&cfg("a", false), 7));
        assert!(!ev.matches(&cfg("", true)));
        let rule = AgentRunFinishedEvent {
            flow_id: None,
            flow_run_id: None,
            agent_id: None,
            recipe_id: Some("r".into()),
            outcome: Some(RULE_BROKE.into()),
            ..ev
        };
        let on = |recipe: &str, outcome: &str| AgentRunFinishedConfig {
            recipe_id: recipe.into(),
            outcome: outcome.into(),
            ..Default::default()
        };
        assert!(rule.matches(&on("r", RULE_BROKE)));
        assert!(rule.matches(&on("", "")));
        assert!(!rule.matches(&on("r", RULE_PASSED)));
        assert!(!rule.matches(&on("other", "")));
    }

    #[test]
    fn message_paths_read_strings_only() {
        let msg = serde_json::json!({ "payload": { "ticket": "t1", "n": 3, "o": {} } });
        assert_eq!(msg_string(&msg, "payload.ticket").as_deref(), Some("t1"));
        assert_eq!(msg_string(&msg, "payload.n").as_deref(), Some("3"));
        assert_eq!(msg_string(&msg, "payload.o"), None);
        assert_eq!(msg_string(&msg, "payload.none"), None);
        assert!(subject_is_valid("repo#12"));
        assert!(!subject_is_valid(" "));
    }
}
