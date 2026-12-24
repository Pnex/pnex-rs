//! Ontology core (docs/architecture/ontology.md D176–D191): org object and
//! link types, objects, temporal links, queries, graph, series, packs,
//! case timelines (cases.md).
//!
//! Shared by the HTTP controller (`controllers/ontology.rs`) and the
//! assistant tools: same validations, same 409. The org always comes from
//! the principal (R1); write roles are checked here (R2, D188).
//!
//! Identity rows of system objects are written by database triggers
//! (migration `m20261011_000002_ontology`); this module never inserts them.

pub mod action_run;
pub mod actions;
pub mod aggregate;
pub mod approvals;
pub mod branches;
pub mod cases;
pub mod changes;
pub mod composed;
mod convert;
pub mod derived;
pub mod erase;
pub mod evidence;
pub mod external_ids;
pub mod feed;
pub mod flow_nodes;
pub mod flow_trials;
pub mod graph;
pub mod hierarchy;
mod identity;
pub mod imports;
pub mod link_types;
pub mod links;
mod matching;
pub mod object_sets;
pub mod objects;
pub mod opposition;
pub mod outbox;
pub mod packs;
pub mod processes;
pub mod proposal_routing;
pub mod proposals;
pub mod query;
pub mod recurrence;
pub mod redact;
pub mod row_policies;
pub mod scenarios;
pub mod series;
pub mod transition_rules;
pub mod transitions;
pub mod type_plan;
pub mod types;
pub mod write_back;

use pnex_core::ontology::{
    system_link_types, system_object_types, LinkTypeDef, ObjectTypeDef, WriteRole,
};
use sea_orm::{ConnectionTrait, DbErr, EntityTrait, QueryFilter};

use crate::models::_entities::sea_orm_active_enums::OrgMemberRole;
use crate::models::_entities::{link_types as lt, object_type_versions, object_types};

#[derive(Debug, thiserror::Error)]
pub enum OntologyError {
    #[error("invalid {field}: {token}")]
    Invalid { field: String, token: String },
    #[error("not found")]
    NotFound,
    #[error("key taken")]
    KeyTaken,
    /// Type or link type keys of a pack the org holds as its own (D1159).
    #[error("pack keys taken: {}", keys.join(", "))]
    PackKeysTaken { keys: Vec<String> },
    #[error("version conflict (current {current})")]
    VersionConflict { current: i32 },
    /// A type still has live objects (or a link type open links).
    #[error("type in use")]
    TypeInUse,
    /// A blocked definition takes no new object, value or link (D1447); `kind` is `type`,
    /// `property` or `link_type`.
    #[error("{kind} {key} retired")]
    Retired { kind: &'static str, key: String },
    /// Only a draft or a blocked definition is deleted (D1447).
    #[error("{kind} {key} still active")]
    StillActive { kind: &'static str, key: String },
    /// Rules, deployed flows, dashboards or applications name the object set (D1441).
    #[error("object set in use: {}", names.join(", "))]
    SetInUse { names: Vec<String> },
    /// Too many actions of this caller wait for a person (D1438).
    #[error("too many asked actions wait")]
    AsksFull { cap: i64 },
    /// The scenario is no longer open, or no longer submitted (D1448).
    #[error("scenario {status}")]
    ScenarioClosed { status: &'static str },
    /// The branch is no longer open, or no longer submitted (D1449).
    #[error("branch {status}")]
    BranchClosed { status: &'static str },
    /// The branch holds its most changes (D1449).
    #[error("branch full")]
    BranchFull { cap: usize },
    /// Changed on the main version since the branch changed them: a person keeps one (D1449).
    #[error("branch conflict: {}", changes.join(", "))]
    BranchConflict { changes: Vec<String> },
    /// Changes of the branch still wait for their agreement (D1449).
    #[error("branch waits: {}", changes.join(", "))]
    BranchWaiting { changes: Vec<String> },
    /// The scenario plays over a branch not merged yet (D1449).
    #[error("scenario branch open")]
    ScenarioBranchOpen,
    /// The scenario holds its most steps (D1448).
    #[error("scenario full")]
    ScenarioFull { cap: usize },
    /// An action of the scenario changed since it was played: remove it, then play it again (D1448).
    #[error("scenario stale at step {step}")]
    ScenarioStale { step: usize },
    /// Stored values would become wrong and no conversion says what becomes of them (D1437).
    #[error(
        "type breaking: {}",
        pnex_core::ontology::conversion::summary(breaking)
    )]
    TypeBreaking {
        breaking: Vec<pnex_core::ontology::conversion::Breaking>,
    },
    /// The change has an effect: it is written with the fingerprint of its plan (D1510).
    #[error("type plan required")]
    TypePlanRequired,
    /// The fingerprint joined is not the one of the plan of today.
    #[error("type plan stale")]
    TypePlanStale,
    /// The change converts values or breaks a dependent: a person applies it.
    #[error("type change needs a person")]
    TypePerson,
    /// The org locked these types: no breaking change.
    #[error("type locked")]
    TypeLocked {
        types: Vec<pnex_core::ontology::type_plan::LockedType>,
    },
    /// The caller's role is below the type's write role (D188).
    #[error("write forbidden")]
    WriteForbidden,
    /// System types, system link types and native titles are read-only here.
    #[error("system read only")]
    SystemReadOnly,
    /// An aggregate on what the caller may not read would reveal it (D582).
    #[error("aggregate on hidden {property}")]
    AggregateHidden { property: String },
    /// One aggregate ran past its time cap (D586).
    #[error("aggregate timeout")]
    AggregateTimeout,
    /// A path search stopped at its cap before finding a path (D589).
    #[error("path search incomplete")]
    PathIncomplete,
    /// The link type does not admit these ends.
    #[error("link not allowed")]
    LinkNotAllowed,
    /// One-to-one / one-to-many violated by an open link.
    #[error("link cardinality")]
    LinkCardinality,
    /// Two objects would be both one entity and different ones (D1403).
    #[error("identity conflict")]
    IdentityConflict,
    /// `same_as` between two people, or between two groups of several records, written by
    /// something else than a person (D1405).
    #[error("identity needs a person")]
    IdentityPerson,
    /// `corroborated` needs two pieces of distinct origins (cases.md K7).
    #[error("claim unsourced")]
    ClaimUnsourced,
    /// A person joins a case only once its processing basis is declared (K38).
    #[error("case legal basis required")]
    CaseLegalBasisRequired,
    /// A `member_only` link written by other than a member, or outside a
    /// case (markets-research.md D742).
    #[error("link member only")]
    LinkMemberOnly,
    /// The proposal was already reviewed the other way (K30).
    #[error("case proposal stale")]
    CaseProposalStale,
    /// The proposal was already decided the other way, or superseded (D373).
    #[error("proposal decided")]
    ProposalDecided,
    /// The person who filed the proposal may not accept it (parts-docs.md PD1d).
    #[error("proposal own")]
    ProposalOwn,
    /// Not an approver of the current step, or approved already (D1064).
    #[error("proposal not approver")]
    ProposalNotApprover,
    /// No declared transition from `from` to `to` (D1062).
    #[error("transition refused: {property} {from} -> {to}")]
    TransitionRefused {
        property: String,
        from: String,
        to: String,
    },
    /// The author lacks the transition's permission or role (D1062).
    #[error("transition forbidden: {property} -> {to}")]
    TransitionForbidden { property: String, to: String },
    /// The transition is made by someone else (business-automation.md D1411).
    #[error("the transition is made by someone else")]
    TransitionPerformer {
        property: String,
        to: String,
        by: pnex_core::ontology::schema::Performer,
    },
    /// The transition needs approvals: nothing is written yet (D1062, D1064).
    #[error("transition needs approval")]
    TransitionNeedsApproval {
        routing: Box<pnex_core::ontology::proposal::Routing>,
    },
    /// The change became proposal `0`, waiting for its approvals (D1062).
    #[error("transition proposed: {0}")]
    TransitionProposed(uuid::Uuid),
    /// A track file that cannot be imported (`err_codes::TRACK_IMPORT_*`).
    #[error("track import: {0}")]
    TrackImport(&'static str),
    /// No deployed flow holds a trigger for the invoked action (D183).
    #[error("action has no flow")]
    ActionNoFlow,
    /// Conditions of the action do not hold (D1438).
    #[error("action refused")]
    ActionRefused {
        refused: Vec<pnex_core::ontology::action_write::ActionRefusal>,
    },
    /// What the action wrote moved since: no undo (D1439).
    #[error("action changed since")]
    ActionChangedSince,
    /// A filter or an object set is changed by its author (D1440, D1441).
    #[error("not the author")]
    NotAuthor,
    /// A property made unique is already shared by live objects (D302).
    #[error("unique duplicates")]
    UniqueDuplicates {
        property: String,
        values: Vec<String>,
    },
    /// An import refused or failed (`err_codes::IMPORT_*`), with its args.
    #[error("import: {code}")]
    Import {
        code: &'static str,
        args: Option<serde_json::Value>,
    },
    /// The action bus (Valkey) is down: nothing was sent.
    #[error("action bus unavailable")]
    ActionUnavailable,
    /// The person objected or was erased: this link would recreate it at
    /// the same account (crm.md D447).
    #[error("opposed")]
    Opposed,
    /// The object was erased (crm.md D446): a shell, never written again
    /// nor given new links.
    #[error("erased")]
    Erased,
    /// Another live object or open link holds this external identity (D369).
    #[error("external id taken")]
    ExternalIdTaken,
    /// The stored external version is not the expected one (D369).
    #[error("external version conflict")]
    ExternalVersionConflict { current: Option<String> },
    #[error(transparent)]
    Db(#[from] DbErr),
}

pub type Result<T> = std::result::Result<T, OntologyError>;

pub fn invalid(field: impl Into<String>, token: impl Into<String>) -> OntologyError {
    OntologyError::Invalid {
        field: field.into(),
        token: token.into(),
    }
}

impl From<(String, String)> for OntologyError {
    fn from((field, token): (String, String)) -> Self {
        Self::Invalid { field, token }
    }
}

/// Every type and link type visible to an org: system ones then the org's.
#[derive(Debug, Clone)]
pub struct OrgSchema {
    pub types: Vec<(ObjectTypeDef, i32, Option<String>)>,
    pub links: Vec<(LinkTypeDef, i32, Option<String>)>,
    /// Who decides the transitions of agents and flows, by type key (D1412).
    pub transition_rules: Vec<(String, pnex_core::ontology::api::TransitionRules)>,
}

impl OrgSchema {
    pub fn object_type(&self, key: &str) -> Option<&ObjectTypeDef> {
        self.types.iter().map(|(t, _, _)| t).find(|t| t.key == key)
    }

    pub fn type_version(&self, key: &str) -> Option<i32> {
        self.types
            .iter()
            .find(|(t, _, _)| t.key == key)
            .map(|(_, v, _)| *v)
    }

    pub fn link_type(&self, key: &str) -> Option<&LinkTypeDef> {
        self.links.iter().map(|(l, _, _)| l).find(|l| l.key == key)
    }

    /// Key of the org's type carrying `role` (D441).
    pub fn type_key(&self, role: &str) -> Option<&str> {
        pnex_core::ontology::roles::key_of(
            self.types
                .iter()
                .map(|(t, _, _)| (t.key.as_str(), t.role.as_deref())),
            role,
        )
    }

    /// Key of the org's link type carrying `role` (D441).
    pub fn link_key(&self, role: &str) -> Option<&str> {
        pnex_core::ontology::roles::key_of(
            self.links
                .iter()
                .map(|(l, _, _)| (l.key.as_str(), l.role.as_deref())),
            role,
        )
    }

    /// Role of the type `key`, if it declares one.
    pub fn type_role(&self, key: &str) -> Option<&str> {
        self.object_type(key).and_then(|t| t.role.as_deref())
    }

    pub fn knows(&self, key: &str) -> bool {
        self.object_type(key).is_some()
    }

    /// The type `type_key` implements the interface `interface` (D1443).
    pub fn implements(&self, type_key: &str, interface: &str) -> bool {
        self.object_type(type_key)
            .is_some_and(|t| t.implements.contains_key(interface))
    }

    /// A type of the org implements the interface `key`.
    pub fn is_interface(&self, key: &str) -> bool {
        self.types
            .iter()
            .any(|(t, _, _)| t.implements.contains_key(key))
    }

    pub fn org_types(&self) -> Vec<ObjectTypeDef> {
        self.types
            .iter()
            .filter(|(t, _, _)| !t.system)
            .map(|(t, _, _)| t.clone())
            .collect()
    }

    pub fn org_links(&self) -> Vec<LinkTypeDef> {
        self.links
            .iter()
            .filter(|(l, _, _)| !l.system)
            .map(|(l, _, _)| l.clone())
            .collect()
    }
}

/// Loads the schema of an org (a handful of rows: no cache).
pub async fn schema<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
) -> std::result::Result<OrgSchema, DbErr> {
    use sea_orm::ColumnTrait;
    let mut types: Vec<(ObjectTypeDef, i32, Option<String>)> = system_object_types()
        .into_iter()
        .map(|t| (t, 0, None))
        .collect();
    let mut org = object_types::Entity::find()
        .filter(object_types::Column::OrgId.eq(org_id))
        .all(db)
        .await?;
    org.sort_by(|a, b| a.key.cmp(&b.key));
    for t in org {
        let v = object_type_versions::Entity::find()
            .filter(object_type_versions::Column::ObjectTypeId.eq(t.id))
            .filter(object_type_versions::Column::Version.eq(t.current_version))
            .one(db)
            .await?;
        let Some(def) = v.and_then(|v| serde_json::from_value::<ObjectTypeDef>(v.definition).ok())
        else {
            continue;
        };
        // An org row under a system key extends the system type (D176).
        if let Some(sys) = types
            .iter_mut()
            .find(|(s, _, _)| s.system && s.key == def.key)
        {
            // Built-in properties of the system type stay first and fixed.
            let extra: Vec<_> = def
                .properties
                .into_iter()
                .filter(|p| !sys.0.properties.iter().any(|b| b.key == p.key))
                .collect();
            sys.0.properties = system_object_types()
                .into_iter()
                .find(|t| t.key == sys.0.key)
                .map(|t| t.properties)
                .unwrap_or_default();
            sys.0.properties.extend(extra);
            sys.1 = t.current_version;
            continue;
        }
        types.push((def, t.current_version, t.pack_key));
    }
    let mut links: Vec<(LinkTypeDef, i32, Option<String>)> = system_link_types()
        .into_iter()
        .map(|l| (l, 0, None))
        .collect();
    let mut org_links = lt::Entity::find()
        .filter(lt::Column::OrgId.eq(org_id))
        .all(db)
        .await?;
    org_links.sort_by(|a, b| a.key.cmp(&b.key));
    for l in org_links {
        // A system key wins: an org row left from a pack that shipped the
        // link before the core took it would list the key twice.
        if links.iter().any(|(s, _, _)| s.system && s.key == l.key) {
            continue;
        }
        if let Ok(def) = serde_json::from_value::<LinkTypeDef>(l.definition) {
            links.push((def, l.version, l.pack_key));
        }
    }
    Ok(OrgSchema {
        types,
        links,
        transition_rules: transition_rules::load(db, org_id).await?,
    })
}

/// D188: may this role write objects of a type requiring `need`?
pub fn role_allows(role: &OrgMemberRole, need: WriteRole) -> bool {
    let rank = |r: &OrgMemberRole| match r {
        OrgMemberRole::Owner => 3,
        OrgMemberRole::Admin => 2,
        OrgMemberRole::Member => 1,
        _ => 0,
    };
    let need = match need {
        WriteRole::Member => 1,
        WriteRole::Admin => 2,
        WriteRole::Owner => 3,
    };
    rank(role) >= need
}

/// Who writes, for provenance (D184) and the D188 lock.
#[derive(Debug, Clone)]
pub struct Actor {
    pub user_id: Option<i64>,
    pub role: OrgMemberRole,
    /// D184 `source_ref`: `manual:<user>`, `import:<pack>`, `api:…`.
    pub source_ref: String,
    /// AI mark and review of what this actor writes (D1066).
    pub ai: AiMark,
    /// What the actor may do with declared transitions (proposals.md D1062).
    pub transitions: TransitionRights,
    /// It copies an outside system (a pipeline, an `@external` upsert): the dates of a
    /// change it gives win over the server's (D723).
    pub source_dates: bool,
    /// Who it is for a transition that names its performer (business-automation.md D1411);
    /// `None`: a machine that is neither an agent nor a flow.
    pub performer: Option<pnex_core::ontology::schema::Performer>,
}

/// What an author may do with the declared transitions of a type (proposals.md D1062).
#[derive(Debug, Clone, Default)]
pub enum TransitionRights {
    /// The managed role of [`Actor::role`].
    #[default]
    Role,
    /// The author's grants, custom roles included.
    Grants(crate::services::iam::Grants),
    /// These approvals were given. They stand for the permission and the role of a
    /// transition that asks for them; any other one asks the rights of who decides.
    Approved(
        Vec<pnex_core::ontology::proposal::ApprovalStep>,
        Box<TransitionRights>,
    ),
    /// The source affirms the state (a pipeline, D998): transitions do not apply.
    Bypass,
}

/// AI mark of an object or link write (D1066), copied into its version.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AiMark {
    /// An LLM wrote it.
    pub generated: bool,
    pub model: Option<String>,
    /// `<uuid>@<number>` of each instruction version that guided it, comma-separated: the
    /// prompt first, then the skill (proposals.md D1136, ai-instructions.md D1175).
    pub instructions: Option<String>,
    /// The person who accepted it (a proposal, the validation gate).
    pub approved_by: Option<i64>,
}

impl Actor {
    pub fn manual(user_id: i64, role: OrgMemberRole) -> Self {
        Self {
            user_id: Some(user_id),
            role,
            source_ref: format!("manual:{user_id}"),
            ai: AiMark::default(),
            transitions: TransitionRights::Role,
            source_dates: false,
            performer: Some(pnex_core::ontology::schema::Performer::Human),
        }
    }
}

pub fn ts(t: &sea_orm::prelude::DateTimeWithTimeZone) -> String {
    t.to_rfc3339()
}

/// Parses an optional RFC 3339 instant; `field` names the error.
pub fn parse_instant(
    field: &str,
    raw: Option<&str>,
) -> Result<Option<sea_orm::prelude::DateTimeWithTimeZone>> {
    match raw.map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(None),
        Some(s) => chrono::DateTime::parse_from_rfc3339(s)
            .map(Some)
            .map_err(|_| invalid(field, pnex_core::err_codes::FIELD_INVALID)),
    }
}
