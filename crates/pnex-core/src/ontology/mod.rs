//! Ontology meta-model (D176–D191, lot L0): object types and link types
//! are **data**, not code.
//!
//! The system types are declared here once; the backend registry derives its
//! containment and relation rules from them (the hand-written `KindSpec` is
//! gone). Org types (lot L1) use the same serde format, loaded from the
//! database and exported as YAML (D186, D190). serde-only, wasm32-safe.

pub mod action;
pub mod action_write;
pub mod aggregate;
pub mod api;
pub mod branch;
pub mod check;
pub mod clue;
pub mod conversion;
pub mod derived;
pub mod external;
pub mod flow;
pub mod graph;
pub mod import;
pub mod interface;
pub mod layout;
pub mod lifecycle;
pub mod meaning;
pub mod money;
pub mod object_set;
pub mod ownership;
pub mod page_render;
pub mod proposal;
pub mod recurrence;
pub mod roles;
pub mod scenario;
pub mod schema;
pub mod trigger;
pub mod type_plan;
pub mod write_back;

use serde::{Deserialize, Serialize};

pub use schema::{PropertyDef, PropertyKind};

/// Translations of a display name by language (`fr`, `en`…): the UI shows
/// the one of its language, else `name`. Packs fill them (O43); an org type
/// may leave them empty.
pub type Names = std::collections::BTreeMap<String, String>;

/// Display text of `name` in `lang` (`fr-FR` or `fr`), else `name` itself.
pub fn localized<'a>(name: &'a str, names: &'a Names, lang: &str) -> &'a str {
    let short = lang.split(['-', '_']).next().unwrap_or(lang);
    names
        .get(short)
        .filter(|n| !n.trim().is_empty())
        .map_or(name, String::as_str)
}

use crate::err_codes::{FIELD_INVALID, FIELD_MAX_LENGTH, FIELD_REQUIRED};
use crate::resources::{
    KIND_DASHBOARD, KIND_DATASET, KIND_DEVICE, KIND_DOC, KIND_FLOW, KIND_FOLDER, KIND_MAP_PIN,
    KIND_MEDIA_ASSET, KIND_TOUR, REL_PLACED_ON,
};

/// A set of object type keys: `"*"` (every type, including types created
/// later) or a list of keys, on the wire and in YAML.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TypeSet {
    Any,
    Only(Vec<String>),
}

impl Serialize for TypeSet {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Any => s.serialize_str("*"),
            Self::Only(keys) => keys.serialize(s),
        }
    }
}

impl<'de> Deserialize<'de> for TypeSet {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Repr {
            Star(String),
            Keys(Vec<String>),
        }
        match Repr::deserialize(d)? {
            Repr::Star(s) if s == "*" => Ok(Self::Any),
            Repr::Star(s) => Err(serde::de::Error::invalid_value(
                serde::de::Unexpected::Str(&s),
                &"\"*\" or a list",
            )),
            Repr::Keys(keys) => Ok(Self::Only(keys)),
        }
    }
}

impl TypeSet {
    pub fn only(keys: &[&str]) -> Self {
        Self::Only(keys.iter().map(|k| k.to_string()).collect())
    }

    pub fn contains(&self, key: &str) -> bool {
        match self {
            Self::Any => true,
            Self::Only(keys) => keys.iter().any(|k| k == key),
        }
    }

    /// The type `key`, or an interface it implements (D1443): `implements(type, interface)`.
    pub fn admits(&self, key: &str, implements: &dyn Fn(&str, &str) -> bool) -> bool {
        match self {
            Self::Any => true,
            Self::Only(keys) => keys.iter().any(|k| k == key || implements(key, k)),
        }
    }
}

/// Minimal org role allowed to write objects of a type (D188).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum WriteRole {
    #[default]
    Member,
    Admin,
    Owner,
}

/// An object type (D176). Containment rules live on the type (D180).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ObjectTypeDef {
    /// `[a-z][a-z0-9_]*`, unique per org; system keys are reserved.
    pub key: String,
    /// Display name; empty for system types (the UI translates their key).
    #[serde(default)]
    pub name: String,
    #[serde(default, skip_serializing_if = "Names::is_empty")]
    pub names: Names,
    /// What an object of this type stands for (ontology.md D1220), in English: shown under its
    /// name and given to every AI that reads the object.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// The description by language.
    #[serde(default, skip_serializing_if = "Names::is_empty")]
    pub descriptions: Names,
    /// Icon name of the UI icon set.
    #[serde(default)]
    pub icon: String,
    /// Colour of its objects in a case graph (cases.md D1511), one of [`TYPE_COLORS`]; none
    /// = the colour of its family.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// System types are native tables exposed through an adapter (D177);
    /// they cannot be deleted.
    #[serde(default)]
    pub system: bool,
    #[serde(default)]
    pub properties: Vec<PropertyDef>,
    #[serde(default)]
    pub write_role: WriteRole,
    /// Types this one may contain; `None` = contains nothing.
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(value_type = Option<serde_json::Value>))]
    pub may_contain: Option<TypeSet>,
    /// Types this one may be contained in; `None` = never contained.
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(value_type = Option<serde_json::Value>))]
    pub may_be_contained_in: Option<TypeSet>,
    /// Operations invocable on the objects of this type (D183).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<ActionDef>,
    /// Classification of the title (crm.md D442): a person's title is its
    /// name, masked and erased like a personal property.
    #[serde(default, skip_serializing_if = "schema::Classification::is_internal")]
    pub title_classification: schema::Classification,
    /// The two dates of a fact (markets-research.md D915): which property
    /// says when it is true in the world, which one when it became known.
    #[serde(default, skip_serializing_if = "FactTimes::is_empty")]
    pub times: FactTimes,
    /// Shared concept this type stands for (D441, [`roles::OBJECT`]): the engine
    /// finds the type by it, never by its key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    /// Types an object of this one is never linked to, whatever the link
    /// type, the actor or the pack declaring it (markets-research.md D933:
    /// a platform pseudonym is never tied to a person). The type need not
    /// be installed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub never_linked_to: Vec<String>,
    /// What says that two objects of this type are one real entity, or are not
    /// (ontology-identity.md D1405): read by the flow node `identity_match`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub clues: Vec<clue::Clue>,
    /// Values computed at read from the objects a path of links reaches (D1444).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub derived: Vec<derived::DerivedDef>,
    /// The interfaces it implements, each field mapped to one of its properties (D1443).
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub implements: interface::Implements,
    /// Where it is in its life (ontology-evolution.md D1447); always written, so an absent one means
    /// "unchanged" in an update (`lifecycle::keep_stored`).
    #[serde(default)]
    pub lifecycle: lifecycle::Lifecycle,
}

/// Properties holding the dates of a fact (D915). A read at an instant
/// before `known_at` leaves the object out; without a declaration a
/// property named `known_at` plays that part (D531).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct FactTimes {
    /// Property (date or date-time) of when the fact is true in the world.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_property: Option<String>,
    /// Property (date-time) of when the fact became known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub known_property: Option<String>,
}

impl FactTimes {
    pub fn is_empty(&self) -> bool {
        self.event_property.is_none() && self.known_property.is_none()
    }
}

/// The property read as the knowledge time when a type declares none.
pub const DEFAULT_KNOWN_AT: &str = "known_at";

/// The colours a type may take in a case graph: the category tokens of the design system.
pub const TYPE_COLORS: &[&str] = &[
    "cat-1", "cat-2", "cat-3", "cat-4", "cat-5", "cat-6", "cat-7", "cat-8",
];

/// An action declared on a type (D183): invoked from the object page, journaled. The server
/// applies its declared writes in one transaction (D1438), then the deployed flows holding a
/// matching `action_trigger` node run. Any outside or physical effect is a flow's (D123).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ActionDef {
    /// `[a-z][a-z0-9_]*`, unique within the type.
    pub key: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Names::is_empty")]
    pub names: Names,
    /// Parameters asked at invocation (scalar properties only).
    #[serde(default)]
    pub params: Vec<PropertyDef>,
    /// The UI asks for an explicit confirmation before invoking.
    #[serde(default)]
    pub confirm: bool,
    /// What must hold for the action to run, each with its message (D1438).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conditions: Vec<action_write::ActionCondition>,
    /// What the server writes by itself, all or nothing (D1438).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub writes: Vec<action_write::ActionWrite>,
    /// The interface that declares it (D1443): set when the pack is read, so a trigger on
    /// the interface hears it on every type.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub interface: String,
}

/// A link type (D179): directed, from a set of types to a set of types.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct LinkTypeDef {
    pub key: String,
    #[serde(default)]
    pub name: String,
    #[serde(default, skip_serializing_if = "Names::is_empty")]
    pub names: Names,
    /// Name read from the target side (« is measured by »).
    #[serde(default)]
    pub inverse_name: String,
    #[serde(default, skip_serializing_if = "Names::is_empty")]
    pub inverse_names: Names,
    /// What an open link of this type asserts (ontology.md D1220), in English: shown under its
    /// name and given to every AI that reads the object.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// The description by language.
    #[serde(default, skip_serializing_if = "Names::is_empty")]
    pub descriptions: Names,
    #[serde(default)]
    pub system: bool,
    /// Source types: `"*"` or a list of type keys.
    #[cfg_attr(feature = "openapi", schema(value_type = serde_json::Value))]
    pub from_types: TypeSet,
    /// Target types: `"*"` or a list of type keys.
    #[cfg_attr(feature = "openapi", schema(value_type = serde_json::Value))]
    pub to_types: TypeSet,
    /// A source has at most one open link of this type.
    #[serde(default)]
    pub one_target: bool,
    /// A target has at most one open link of this type.
    #[serde(default)]
    pub one_source: bool,
    /// The link holds both ways (business-relations.md D1262, a competitor): one open link
    /// per pair whichever end it is written from, and a query follows it from either end.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub symmetric: bool,
    /// Where it is in its life (ontology-evolution.md D1447); always written, so an absent one means
    /// "unchanged" in an update (`lifecycle::keep_stored`).
    #[serde(default)]
    pub lifecycle: lifecycle::Lifecycle,
    /// The link points at what proves its source (external-apps.md
    /// D437): followed by `GET /objects/{id}/evidence`, and given the
    /// pieces of a web proof sealed on its target.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub evidence: bool,
    /// Erasing a target whose title is personal also erases the sources of
    /// these links, open or closed: they hold what that person said or did
    /// (crm.md D610).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub erase_sources: bool,
    /// Erasing a source whose title is personal proposes erasing the targets
    /// of these links, open or closed: they are shared with other people, so
    /// a person decides (crm.md D610).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub propose_erase_targets: bool,
    /// A judgement only a member writes, from a case that holds the
    /// source: never an import, a service or the assistant
    /// (markets-research.md D742, a market move attributed to a cause).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub member_only: bool,
    /// A failure of the source may reach the target (cases.md
    /// D905): a causal chain only follows these links, in their direction,
    /// open at the instant of the cause.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub propagates_failure: bool,
    /// The end that gathers the other in the Story view of a case
    /// (cases.md D1130): an organization its staff, a website its pages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bundle: Option<BundleEnd>,
    /// Shared concept this link type stands for (D441, [`roles::LINK`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    /// Attributes carried by each link (scalar properties only).
    #[serde(default)]
    pub attributes: Vec<PropertyDef>,
    /// A composed link (ontology-evolution.md D1451): the links it crosses, from a `from_types` object
    /// to a `to_types` one. Computed at read, never written.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub path: Vec<api::Hop>,
}

/// End of a link that gathers the other one (cases.md D1130).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum BundleEnd {
    Source,
    Target,
}

impl LinkTypeDef {
    /// `implements(type, interface)` says which interfaces a type implements (D1443).
    pub fn allows(
        &self,
        key: &str,
        from: &str,
        to: &str,
        implements: &dyn Fn(&str, &str) -> bool,
    ) -> bool {
        // A composed link is never written (D1451).
        self.key == key
            && self.path.is_empty()
            && self.from_types.admits(from, implements)
            && self.to_types.admits(to, implements)
            && (!is_identity_link(key) || from == to)
    }

    /// The ends in the order they are stored: a symmetric link has one order per pair, so
    /// that the open-pair index refuses its double.
    pub fn ordered<T: Ord>(&self, source: T, target: T) -> (T, T) {
        match self.symmetric && target < source {
            true => (target, source),
            false => (source, target),
        }
    }
}

/// Does this link type judge whether two objects are one real entity (D1402)?
pub fn is_identity_link(key: &str) -> bool {
    key == REL_SAME_AS || key == REL_DIFFERENT_FROM
}

/// Is `key` taken by a system type or a system link type?
pub fn is_system_key(key: &str) -> bool {
    system_object_types().iter().any(|t| t.key == key)
        || system_link_types().iter().any(|l| l.key == key)
}

fn check_name(field: &str, name: &str) -> Result<(), schema::FieldError> {
    if name.trim().is_empty() {
        return Err((field.into(), FIELD_REQUIRED.into()));
    }
    if name.chars().count() > schema::NAME_MAX {
        return Err((
            field.into(),
            format!("{FIELD_MAX_LENGTH}:{}", schema::NAME_MAX),
        ));
    }
    Ok(())
}

fn check_set(
    field: &str,
    set: &Option<TypeSet>,
    known: &dyn Fn(&str) -> bool,
) -> Result<(), schema::FieldError> {
    match set {
        Some(TypeSet::Only(keys)) if keys.iter().any(|k| !known(k)) => {
            Err((field.into(), FIELD_INVALID.into()))
        }
        _ => Ok(()),
    }
}

impl ObjectTypeDef {
    /// A system type backed by its own table (D42 kinds): its objects are
    /// created and deleted by their pages. A system type without a native
    /// table (`case`) lives entirely in `objects`, written like org types.
    pub fn native(&self) -> bool {
        self.system && crate::resources::KINDS.contains(&self.key.as_str())
    }

    /// The labels kind of this type's objects (SEC-97): a native type keeps
    /// its key, any other type is `object:<key>`, so an org type never
    /// shares a kind with a label-only kind (`rule`, `function`…).
    pub fn label_kind(&self) -> String {
        if self.native() {
            self.key.clone()
        } else {
            object_label_kind(&self.key)
        }
    }

    /// Checks an org type definition; `known` answers whether a type key
    /// exists (system, org, or this type itself).
    pub fn check(&self, known: &dyn Fn(&str) -> bool) -> Result<(), schema::FieldError> {
        if !schema::valid_key(&self.key) || is_system_key(&self.key) {
            return Err(("key".into(), FIELD_INVALID.into()));
        }
        check_name("name", &self.name)?;
        schema::check_description("description", &self.description, &self.descriptions)?;
        if self.icon.len() > schema::KEY_MAX {
            return Err(("icon".into(), FIELD_INVALID.into()));
        }
        if self
            .color
            .as_deref()
            .is_some_and(|c| !TYPE_COLORS.contains(&c))
        {
            return Err(("color".into(), FIELD_INVALID.into()));
        }
        if self.system {
            return Err(("system".into(), FIELD_INVALID.into()));
        }
        self.lifecycle.check("lifecycle")?;
        check_set("may_contain", &self.may_contain, known)?;
        check_set("may_be_contained_in", &self.may_be_contained_in, known)?;
        if self.never_linked_to.iter().any(|k| !schema::valid_key(k)) {
            return Err(("never_linked_to".into(), FIELD_INVALID.into()));
        }
        if self
            .role
            .as_deref()
            .is_some_and(|r| !roles::OBJECT.contains(&r))
        {
            return Err(("role".into(), FIELD_INVALID.into()));
        }
        schema::check_defs(&self.properties, "properties", known)?;
        clue::check(&self.clues, &self.properties)?;
        derived::check(&self.derived, &self.properties)?;
        interface::check(self)?;
        let kind_of = |key: &Option<String>| {
            key.as_ref().map(|k| {
                self.properties
                    .iter()
                    .find(|p| &p.key == k)
                    .map(|p| &p.kind)
            })
        };
        if let Some(k) = kind_of(&self.times.known_property) {
            if !matches!(k, Some(PropertyKind::DateTime)) {
                return Err(("times.known_property".into(), FIELD_INVALID.into()));
            }
        }
        if let Some(k) = kind_of(&self.times.event_property) {
            if !matches!(k, Some(PropertyKind::DateTime | PropertyKind::Date)) {
                return Err(("times.event_property".into(), FIELD_INVALID.into()));
            }
        }
        for (i, a) in self.actions.iter().enumerate() {
            let field = format!("actions.{i}");
            if !schema::valid_key(&a.key) {
                return Err((format!("{field}.key"), FIELD_INVALID.into()));
            }
            if self.actions[..i].iter().any(|b| b.key == a.key) {
                return Err((format!("{field}.key"), "duplicate".into()));
            }
            check_name(&format!("{field}.name"), &a.name)?;
            if a.params.iter().any(|p| p.kind.is_temporal()) {
                return Err((format!("{field}.params"), FIELD_INVALID.into()));
            }
            schema::check_defs(&a.params, &format!("{field}.params"), known)?;
            action_write::check(a, &self.properties)
                .map_err(|(f, t)| (format!("{field}.{f}"), t))?;
        }
        Ok(())
    }

    pub fn action(&self, key: &str) -> Option<&ActionDef> {
        self.actions.iter().find(|a| a.key == key)
    }

    /// Whether this type forbids any link with objects of `other` (D933).
    pub fn refuses_link_with(&self, other: &str) -> bool {
        self.never_linked_to.iter().any(|k| k == other)
    }

    /// The property read as the knowledge time of its objects (D915).
    pub fn known_at_key(&self) -> &str {
        self.times
            .known_property
            .as_deref()
            .unwrap_or(DEFAULT_KNOWN_AT)
    }
}

impl LinkTypeDef {
    pub fn check(&self, known: &dyn Fn(&str) -> bool) -> Result<(), schema::FieldError> {
        if !schema::valid_key(&self.key) || is_system_key(&self.key) {
            return Err(("key".into(), FIELD_INVALID.into()));
        }
        check_name("name", &self.name)?;
        self.lifecycle.check("lifecycle")?;
        schema::check_description("description", &self.description, &self.descriptions)?;
        if self.inverse_name.chars().count() > schema::NAME_MAX {
            return Err((
                "inverse_name".into(),
                format!("{FIELD_MAX_LENGTH}:{}", schema::NAME_MAX),
            ));
        }
        if self.system {
            return Err(("system".into(), FIELD_INVALID.into()));
        }
        check_set("from_types", &Some(self.from_types.clone()), known)?;
        check_set("to_types", &Some(self.to_types.clone()), known)?;
        // A composed link crosses 2 to MAX_HOPS links and carries nothing of its own (D1451).
        if !self.path.is_empty()
            && (self.path.len() < 2
                || self.path.len() > api::MAX_HOPS
                || self
                    .path
                    .iter()
                    .any(|h| !schema::valid_key(&h.link_type) || h.link_type == self.key)
                || self.symmetric
                || !self.attributes.is_empty())
        {
            return Err(("path".into(), FIELD_INVALID.into()));
        }
        // One meaning read from either end: same types, same name, no cardinality of an end.
        if self.symmetric
            && (self.from_types != self.to_types
                || self.inverse_name != self.name
                || self.one_target
                || self.one_source)
        {
            return Err(("symmetric".into(), FIELD_INVALID.into()));
        }
        if self.attributes.iter().any(|a| a.kind.is_temporal()) {
            return Err(("attributes".into(), FIELD_INVALID.into()));
        }
        if self
            .role
            .as_deref()
            .is_some_and(|r| !roles::LINK.contains(&r))
        {
            return Err(("role".into(), FIELD_INVALID.into()));
        }
        schema::check_defs(&self.attributes, "attributes", known)
    }
}

/// The system object types, i.e. the D42 kinds as data.
pub fn system_object_types() -> Vec<ObjectTypeDef> {
    // Business objects: stored in a folder, contain nothing.
    let leaf = |key: &str| ObjectTypeDef {
        lifecycle: Default::default(),
        names: Default::default(),
        description: String::new(),
        descriptions: Default::default(),
        key: key.into(),
        name: String::new(),
        icon: String::new(),
        color: None,
        system: true,
        properties: Vec::new(),
        write_role: WriteRole::Member,
        may_contain: None,
        may_be_contained_in: Some(TypeSet::only(&[KIND_FOLDER])),
        actions: Vec::new(),
        title_classification: Default::default(),
        times: Default::default(),
        role: None,
        never_linked_to: Vec::new(),
        clues: Vec::new(),
        derived: Vec::new(),
        implements: Default::default(),
    };
    vec![
        leaf(KIND_DEVICE),
        leaf(KIND_MEDIA_ASSET),
        leaf(KIND_DASHBOARD),
        leaf(KIND_TOUR),
        leaf(KIND_FLOW),
        leaf(KIND_DOC),
        leaf(KIND_DATASET),
        // A POI holds storage folders in its drawer.
        ObjectTypeDef {
            may_contain: Some(TypeSet::only(&[KIND_FOLDER])),
            ..leaf(KIND_MAP_PIN)
        },
        // The pure organisation container holds every type.
        ObjectTypeDef {
            may_contain: Some(TypeSet::Any),
            ..leaf(KIND_FOLDER)
        },
        // Investigation case (cases.md): its events and its undated
        // pieces are `in_case` links, its other members are what the events
        // involve; sub-cases by containment.
        ObjectTypeDef {
            icon: "book".into(),
            color: None,
            properties: case_properties(),
            may_contain: Some(TypeSet::only(&[KIND_CASE])),
            may_be_contained_in: Some(TypeSet::only(&[KIND_FOLDER, KIND_CASE])),
            ..leaf(KIND_CASE)
        },
        // Dated event, the pivot of a case (cases.md K20): an
        // instant or a period, to which objects are attached by `involves`.
        ObjectTypeDef {
            icon: "layers".into(),
            color: None,
            properties: event_properties(),
            ..leaf(KIND_EVENT)
        },
        // Minimal analysis note (K34): a hypothesis or remark attached to an
        // event without installing a pack.
        ObjectTypeDef {
            icon: "file-text".into(),
            color: None,
            properties: vec![prop(
                NOTE_BODY,
                PropertyKind::Text {
                    max_len: Some(4000),
                },
            )],
            ..leaf(KIND_NOTE)
        },
    ]
}

fn event_properties() -> Vec<PropertyDef> {
    vec![
        prop(EVENT_OCCURRED, PropertyKind::FuzzyTime),
        prop(
            EVENT_NOTE,
            PropertyKind::Text {
                max_len: Some(4000),
            },
        ),
        prop(
            EVENT_ORIGIN,
            PropertyKind::Enum {
                values: EVENT_ORIGINS.iter().map(|v| v.to_string()).collect(),
            },
        ),
        prop(EVENT_LOCATION, PropertyKind::GeoPoint),
        prop(EVENT_AMOUNT, PropertyKind::Money),
    ]
}

fn prop(key: &str, kind: PropertyKind) -> PropertyDef {
    PropertyDef {
        lifecycle: Default::default(),
        constraint: None,
        many: false,
        names: Default::default(),
        description: String::new(),
        descriptions: Default::default(),
        key: key.into(),
        name: String::new(),
        kind,
        required: false,
        unique: false,
        pack: None,
        colors: Default::default(),
        labels: Default::default(),
        classification: Default::default(),
        contact_point: false,
        history: None,
        transitions: Vec::new(),
        due_hours: Default::default(),
        normalize: None,
        unique_with: Vec::new(),
        normalize_by: None,
        final_of: None,
        final_by: None,
        input_of: None,
    }
}

fn threshold(key: &str, unit: &str, min: f64, max: f64) -> PropertyDef {
    prop(
        key,
        PropertyKind::Number {
            unit: Some(unit.into()),
            min: Some(min),
            max: Some(max),
        },
    )
}

fn case_properties() -> Vec<PropertyDef> {
    vec![
        prop(
            CASE_QUESTION,
            PropertyKind::Text {
                max_len: Some(1000),
            },
        ),
        PropertyDef {
            required: true,
            ..prop(
                CASE_STATUS,
                PropertyKind::Enum {
                    values: CASE_STATUSES.iter().map(|v| v.to_string()).collect(),
                },
            )
        },
        prop(CASE_LEGAL_BASIS, PropertyKind::Text { max_len: Some(255) }),
        threshold(CASE_COPRESENCE_DISTANCE_M, "m", 1.0, 1_000.0),
        threshold(CASE_COPRESENCE_MIN_S, "s", 10.0, 86_400.0),
        threshold(CASE_STOP_DIAMETER_M, "m", 1.0, 1_000.0),
        threshold(CASE_STOP_MIN_S, "s", 60.0, 86_400.0),
        threshold(CASE_SIGNAL_GAP_S, "s", 10.0, 86_400.0),
        threshold(CASE_CAUSAL_MIN_LIFT, "", 1.0, 1_000.0),
        prop(
            CASE_CONCLUSION_PAGE,
            PropertyKind::Ref {
                to_type: crate::resources::KIND_DOC.into(),
            },
        ),
        PropertyDef {
            unique: true,
            ..prop(CASE_WATCH_KEY, PropertyKind::Text { max_len: Some(255) })
        },
        prop(
            CASE_WATCH_STATE,
            PropertyKind::Enum {
                values: CHECK_RESULTS.iter().map(|v| v.to_string()).collect(),
            },
        ),
    ]
}

/// Investigation case (cases.md K1): system type without a native table.
pub const KIND_CASE: &str = "case";
/// Labels kind of a case object (SEC-97).
pub const LABEL_KIND_CASE: &str = "object:case";
/// Prefix of the labels kind of an object outside the native tables.
pub const OBJECT_LABEL_PREFIX: &str = "object:";

/// `object:<type_key>`, the labels kind of an object of a non-native type.
pub fn object_label_kind(type_key: &str) -> String {
    format!("{OBJECT_LABEL_PREFIX}{type_key}")
}
pub const CASE_QUESTION: &str = "question";
pub const CASE_STATUS: &str = "status";
pub const CASE_STATUSES: [&str; 3] = ["open", CASE_CONCLUDED, "archived"];
pub const CASE_CONCLUDED: &str = "concluded";
/// Declared processing basis of the personal data in the case: required
/// before a person is attached (cases.md K38).
pub const CASE_LEGAL_BASIS: &str = "legal_basis";
/// Detector thresholds of the case (K30); unset = the detector default.
pub const CASE_COPRESENCE_DISTANCE_M: &str = "copresence_distance_m";
pub const CASE_COPRESENCE_MIN_S: &str = "copresence_min_s";
pub const CASE_STOP_DIAMETER_M: &str = "stop_diameter_m";
pub const CASE_STOP_MIN_S: &str = "stop_min_s";
pub const CASE_SIGNAL_GAP_S: &str = "signal_gap_s";
/// Lift a causal chain must reach to be proposed (cases.md D908).
pub const CASE_CAUSAL_MIN_LIFT: &str = "causal_min_lift";
/// The page holding the conclusion (K8), versioned when the case concludes.
pub const CASE_CONCLUSION_PAGE: &str = "conclusion_page";
/// Key by which a check run finds its watch case (D429), unique per org.
pub const CASE_WATCH_KEY: &str = "watch_key";
/// Worst latest result of every check of a watch case (D429).
pub const CASE_WATCH_STATE: &str = "watch_state";
/// Result of a check or of one of its rules, best to worst (D426).
pub const CHECK_RESULTS: [&str; 3] = ["ok", "unknown", "finding"];
/// An event of the case, or an undated piece of it (K22): any object →
/// case; removing it closes the link. Roles live on `involves`.
pub const REL_IN_CASE: &str = "in_case";

/// Dated event (cases.md K20): system type without a native table.
pub const KIND_EVENT: &str = "event";
/// When it happened, at the precision known (instant or `range` period).
pub const EVENT_OCCURRED: &str = "occurred";
/// Analysis note: what is established, what is not, and from where.
pub const EVENT_NOTE: &str = "note";
/// How the event entered the case.
pub const EVENT_ORIGIN: &str = "origin";
pub const EVENT_ORIGINS: [&str; 5] = ["manual", "detection", "signal", "import", EVENT_ORIGIN_FLOW];
/// Written by a deployed flow's `check_record` (D428), provenance `flow:<id>@<version>`.
pub const EVENT_ORIGIN_FLOW: &str = "flow";
/// Place set by hand when no attached object locates the event.
pub const EVENT_LOCATION: &str = "location";
/// Money moved by the event: with `payer` and `payee` attachments, the
/// event is a payment (cases.md K55).
pub const EVENT_AMOUNT: &str = "amount";
/// Analysis note (K34): system type without a native table.
pub const KIND_NOTE: &str = "note";
pub const NOTE_BODY: &str = "body";
/// Attachment of an object to an event (K21), role chosen at attach time.
pub const REL_INVOLVES: &str = "involves";
pub const INVOLVES_ROLE: &str = "role";
pub const INVOLVES_ROLES: [&str; 7] = [
    "evidence",
    "actor",
    "context",
    "hypothesis",
    "source",
    "payer",
    "payee",
];
/// Roles of the two ends of a payment (K55).
pub const ROLE_PAYER: &str = "payer";
pub const ROLE_PAYEE: &str = "payee";
/// Free qualifier of the attachment ("witness", "operator on duty").
pub const INVOLVES_DETAIL: &str = "detail";
/// A tracker gives the position of an object while the link is open (K25).
pub const REL_TRACKS: &str = "tracks";
/// A media shows an object: its gallery (assisted-creation.md D231).
pub const REL_DEPICTS: &str = "depicts";
pub const DEPICTS_ROLE: &str = "role";
pub const DEPICTS_ROLES: [&str; 5] = [ROLE_REFERENCE, ROLE_MODEL, "voice", ROLE_POSE, "render"];
/// Reference picture (face, outfit…), sent later to generation providers.
pub const ROLE_REFERENCE: &str = "reference";
/// 3D model (GLB), shown in the 3D viewer.
pub const ROLE_MODEL: &str = "model";
/// Thumbnail of a named pose of a 3D model.
pub const ROLE_POSE: &str = "pose";
/// `depicts` attribute: name of a pose.
pub const DEPICTS_NAME: &str = "name";
/// `depicts` attribute: bone rotations of a pose, JSON
/// `{"bone": [x, y, z, w]}` (only bones moved from the rest pose).
pub const DEPICTS_POSE: &str = "pose";
/// `depicts` attribute: the 3D model (media object id) a pose belongs to.
pub const DEPICTS_MODEL: &str = "model";
/// `depicts` attribute: the picture is the object's main image, drawn in a case graph
/// (cases.md D1511); one open link per object holds it, never a 3D model nor a voice.
pub const DEPICTS_MAIN: &str = "main";
/// Roles a main image may have: pictures.
pub const MAIN_ROLES: [&str; 3] = [ROLE_REFERENCE, ROLE_POSE, "render"];
/// Longest pose JSON accepted.
pub const POSE_MAX_LEN: usize = 16_000;

/// A pose is a JSON object of finite quaternions keyed by bone name.
pub fn pose_valid(raw: &str) -> bool {
    serde_json::from_str::<std::collections::BTreeMap<String, [f64; 4]>>(raw)
        .is_ok_and(|m| m.values().flatten().all(|v| v.is_finite()))
}

/// The system link types.
pub fn system_link_types() -> Vec<LinkTypeDef> {
    let text = |key: &str| PropertyDef {
        lifecycle: Default::default(),
        constraint: None,
        many: false,
        names: Default::default(),
        description: String::new(),
        descriptions: Default::default(),
        key: key.into(),
        name: String::new(),
        kind: PropertyKind::Text { max_len: Some(255) },
        required: true,
        unique: false,
        pack: None,
        colors: Default::default(),
        labels: Default::default(),
        classification: Default::default(),
        contact_point: false,
        history: None,
        transitions: Vec::new(),
        due_hours: Default::default(),
        normalize: None,
        unique_with: Vec::new(),
        normalize_by: None,
        final_of: None,
        final_by: None,
        input_of: None,
    };
    let link = |key: &str, from: TypeSet, to: TypeSet| LinkTypeDef {
        lifecycle: Default::default(),
        inverse_names: Default::default(),
        names: Default::default(),
        description: String::new(),
        descriptions: Default::default(),
        key: key.into(),
        name: String::new(),
        inverse_name: String::new(),
        system: true,
        from_types: from,
        to_types: to,
        one_target: false,
        one_source: false,
        symmetric: false,
        evidence: false,
        erase_sources: false,
        propose_erase_targets: false,
        member_only: false,
        propagates_failure: false,
        bundle: None,
        role: None,
        attributes: Vec::new(),
        path: Vec::new(),
    };
    vec![
        // Media, dashboard or tour placed on a POI (D39 → D42).
        link(
            REL_PLACED_ON,
            TypeSet::only(&[KIND_MAP_PIN]),
            TypeSet::only(&[KIND_MEDIA_ASSET, KIND_DASHBOARD, KIND_TOUR]),
        ),
        // A device installed at a POI (D43 → D191), one POI at a time.
        LinkTypeDef {
            one_target: true,
            ..link(
                REL_PLACED_AT,
                TypeSet::only(&[KIND_DEVICE]),
                TypeSet::only(&[KIND_MAP_PIN]),
            )
        },
        // A device metric feeds a `series` property of an object (D181):
        // replacing the sensor closes the link and opens another one.
        LinkTypeDef {
            attributes: vec![text(MEASURES_METRIC), text(MEASURES_PROPERTY)],
            ..link(REL_MEASURES, TypeSet::only(&[KIND_DEVICE]), TypeSet::Any)
        },
        // Event or undated piece of a case (K22): removing it closes the link.
        link(REL_IN_CASE, TypeSet::Any, TypeSet::only(&[KIND_CASE])),
        // Object attached to an event (K21): detaching closes the link.
        LinkTypeDef {
            attributes: vec![
                PropertyDef {
                    required: true,
                    ..prop(
                        INVOLVES_ROLE,
                        PropertyKind::Enum {
                            values: INVOLVES_ROLES.iter().map(|v| v.to_string()).collect(),
                        },
                    )
                },
                prop(INVOLVES_DETAIL, PropertyKind::Text { max_len: Some(255) }),
            ],
            ..link(REL_INVOLVES, TypeSet::only(&[KIND_EVENT]), TypeSet::Any)
        },
        // Tracker → tracked object (K25): the object's track is recomposed
        // from successive links, like `measures` for series (D181).
        link(REL_TRACKS, TypeSet::only(&[KIND_DEVICE]), TypeSet::Any),
        // Media shown in an object's gallery (D231): removing it closes the
        // link, the media stays in the library.
        LinkTypeDef {
            attributes: vec![
                PropertyDef {
                    required: true,
                    ..prop(
                        DEPICTS_ROLE,
                        PropertyKind::Enum {
                            values: DEPICTS_ROLES.iter().map(|v| v.to_string()).collect(),
                        },
                    )
                },
                prop(DEPICTS_NAME, PropertyKind::Text { max_len: Some(255) }),
                prop(
                    DEPICTS_POSE,
                    PropertyKind::Text {
                        max_len: Some(POSE_MAX_LEN),
                    },
                ),
                prop(
                    DEPICTS_MODEL,
                    PropertyKind::Ref {
                        to_type: KIND_MEDIA_ASSET.into(),
                    },
                ),
                prop(DEPICTS_MAIN, PropertyKind::Bool),
            ],
            ..link(
                REL_DEPICTS,
                TypeSet::only(&[KIND_MEDIA_ASSET]),
                TypeSet::Any,
            )
        },
        // What a page cites (pages.md P6): kept in step with its text by the server.
        link(REL_MENTIONS, TypeSet::only(&[KIND_DOC]), TypeSet::Any),
        // Two objects, one real entity, or the opposite (ontology-identity.md D1402): never a merge,
        // closing the link undoes it.
        LinkTypeDef {
            description: "Both objects are the same real entity, as judged by someone for the \
                          reason given. Each object keeps its own facts. A shared name, phone, \
                          vehicle or address is a clue, not this link."
                .into(),
            symmetric: true,
            propose_erase_targets: true,
            attributes: vec![identity_reason()],
            ..link(REL_SAME_AS, TypeSet::Any, TypeSet::Any)
        },
        LinkTypeDef {
            description: "The two objects are different real entities, whatever they have in \
                          common. They can never be in the same group of same_as links."
                .into(),
            symmetric: true,
            attributes: vec![identity_reason()],
            ..link(REL_DIFFERENT_FROM, TypeSet::Any, TypeSet::Any)
        },
    ]
}

/// Why two objects are, or are not, one entity: always written, and erased with a person.
fn identity_reason() -> PropertyDef {
    PropertyDef {
        required: true,
        classification: schema::Classification::Personal,
        ..prop(
            IDENTITY_REASON,
            PropertyKind::Text {
                max_len: Some(2000),
            },
        )
    }
}

/// Two objects are one real entity (system link, D1402).
pub const REL_SAME_AS: &str = "same_as";
/// Two objects are different real entities (system link, D1402).
pub const REL_DIFFERENT_FROM: &str = "different_from";
/// Attribute of both: what the judgement rests on.
pub const IDENTITY_REASON: &str = "reason";

/// A page cites an object (system link, pages.md P6).
pub const REL_MENTIONS: &str = "mentions";

/// Device installed at a POI (system link, D191).
pub const REL_PLACED_AT: &str = "placed_at";
/// Device metric bound to an object `series` property (system link, D181).
pub const REL_MEASURES: &str = "measures";
/// `measures` attribute: the device metric name.
pub const MEASURES_METRIC: &str = "metric";
/// `measures` attribute: the object property key.
pub const MEASURES_PROPERTY: &str = "property";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resources::KINDS;

    #[test]
    fn localized_picks_the_language_then_the_name() {
        let names: Names = [("fr".to_string(), "Pompe".to_string())].into();
        assert_eq!(localized("Pump", &names, "fr-FR"), "Pompe");
        assert_eq!(localized("Pump", &names, "fr"), "Pompe");
        assert_eq!(localized("Pump", &names, "en-US"), "Pump");
        let blank: Names = [("fr".to_string(), " ".to_string())].into();
        assert_eq!(localized("Pump", &blank, "fr-FR"), "Pump");
    }

    #[test]
    fn system_types_are_the_live_kinds() {
        let mut keys: Vec<String> = system_object_types()
            .into_iter()
            .filter(ObjectTypeDef::native)
            .map(|t| t.key)
            .collect();
        keys.sort();
        let mut kinds: Vec<String> = KINDS.iter().map(|k| k.to_string()).collect();
        kinds.sort();
        assert_eq!(keys, kinds);
    }

    #[test]
    fn every_referenced_type_exists() {
        let types = system_object_types();
        let links = system_link_types();
        let known = |k: &String| types.iter().any(|t| &t.key == k);
        let sets = types
            .iter()
            .flat_map(|t| [&t.may_contain, &t.may_be_contained_in])
            .flatten()
            .chain(links.iter().map(|l| &l.to_types));
        for set in sets {
            if let TypeSet::Only(keys) = set {
                assert!(keys.iter().all(known), "{keys:?}");
            }
        }
        for l in &links {
            if let TypeSet::Only(keys) = &l.from_types {
                assert!(keys.iter().all(known), "{keys:?}");
            }
        }
    }

    #[test]
    fn an_identity_link_joins_two_objects_of_one_type() {
        for key in [REL_SAME_AS, REL_DIFFERENT_FROM] {
            let links = system_link_types();
            let l = links.iter().find(|l| l.key == key).unwrap();
            assert!(l.symmetric && l.allows(key, "person", "person", &|_, _| false));
            assert!(!l.allows(key, "person", "organization", &|_, _| false));
        }
    }

    #[test]
    fn poses_are_quaternions_by_bone() {
        assert!(pose_valid(r#"{"arm.L": [0, 0, 0.7071, 0.7071]}"#));
        assert!(pose_valid("{}"));
        assert!(!pose_valid(r#"{"arm.L": [0, 0, 1]}"#));
        assert!(!pose_valid(r#"["arm.L"]"#));
        assert!(!pose_valid("<script>"));
    }

    #[test]
    fn serde_roundtrip() {
        let types = system_object_types();
        let json = serde_json::to_string(&types).unwrap();
        assert_eq!(
            serde_json::from_str::<Vec<ObjectTypeDef>>(&json).unwrap(),
            types
        );
        let links = system_link_types();
        let json = serde_json::to_string(&links).unwrap();
        assert_eq!(
            serde_json::from_str::<Vec<LinkTypeDef>>(&json).unwrap(),
            links
        );
    }
}

#[cfg(test)]
mod label_kind_tests {
    use super::*;

    #[test]
    fn only_native_types_keep_their_key_as_labels_kind() {
        let types = system_object_types();
        let of = |k: &str| types.iter().find(|t| t.key == k).unwrap().label_kind();
        assert_eq!(of(crate::resources::KIND_DEVICE), "device");
        assert_eq!(of(KIND_CASE), LABEL_KIND_CASE);
        assert_eq!(object_label_kind("rule"), "object:rule");
    }
}

#[cfg(test)]
mod symmetric_link_tests {
    use super::*;

    #[test]
    fn a_symmetric_link_has_one_order_and_one_name() {
        let base = LinkTypeDef {
            key: "competes_with".into(),
            name: "competes with".into(),
            inverse_name: "competes with".into(),
            symmetric: true,
            system: false,
            ..system_link_types().remove(0)
        };
        let same = LinkTypeDef {
            from_types: TypeSet::only(&["organization"]),
            to_types: TypeSet::only(&["organization"]),
            one_target: false,
            one_source: false,
            attributes: Vec::new(),
            ..base
        };
        assert_eq!(same.check(&|_| true), Ok(()));
        assert_eq!(same.ordered(2, 1), (1, 2));
        assert_eq!(same.ordered(1, 2), (1, 2));
        let directed = LinkTypeDef {
            symmetric: false,
            ..same.clone()
        };
        assert_eq!(directed.ordered(2, 1), (2, 1));
        // Two names, or one target per source, would make the order matter.
        for bad in [
            LinkTypeDef {
                inverse_name: "is beaten by".into(),
                ..same.clone()
            },
            LinkTypeDef {
                one_target: true,
                ..same.clone()
            },
            LinkTypeDef {
                to_types: TypeSet::Any,
                ..same
            },
        ] {
            assert_eq!(
                bad.check(&|_| true),
                Err(("symmetric".into(), FIELD_INVALID.into()))
            );
        }
    }
}

#[cfg(test)]
mod type_color_tests {
    use super::*;

    #[test]
    fn a_type_colour_is_one_of_the_category_tokens() {
        let with = |color: Option<&str>| {
            let mut t: ObjectTypeDef =
                serde_json::from_value(serde_json::json!({ "key": "pump", "name": "Pump" }))
                    .unwrap();
            t.color = color.map(str::to_string);
            t.check(&|_| true)
        };
        assert_eq!(with(None), Ok(()));
        assert_eq!(with(Some("cat-8")), Ok(()));
        for bad in ["cat-9", "red", "#ff0000", ""] {
            assert_eq!(
                with(Some(bad)),
                Err(("color".into(), FIELD_INVALID.into())),
                "{bad}"
            );
        }
    }
}
