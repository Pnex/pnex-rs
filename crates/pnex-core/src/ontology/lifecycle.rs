//! Where a type, a property or a link type is in its life (ontology-evolution.md D1447).
//!
//! Blocked is no stored state: a deprecated definition is blocked from its end date on, so
//! moving the date back makes it deprecated again.

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::schema::{self, FieldError};
use super::ObjectTypeDef;
use crate::err_codes::{FIELD_INVALID, FIELD_MAX_LENGTH, FIELD_REQUIRED};

/// Longest reason of a deprecation.
pub const REASON_MAX: usize = 500;

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Lifecycle {
    /// A draft: it may still be deleted.
    Experimental,
    /// In use: deleting it is refused.
    #[default]
    Active,
    /// Everything works, with a warning; from `ends_on` on, nothing new is created with it.
    Deprecated {
        reason: String,
        #[cfg_attr(feature = "openapi", schema(value_type = String, format = Date))]
        ends_on: NaiveDate,
        /// The key of what replaces it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        replaced_by: Option<String>,
    },
}

/// The state shown to a person, blocked included.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Experimental,
    Active,
    Deprecated,
    Blocked,
}

impl Lifecycle {
    pub fn is_active(&self) -> bool {
        *self == Lifecycle::Active
    }

    pub fn state(&self, today: NaiveDate) -> State {
        match self {
            Lifecycle::Experimental => State::Experimental,
            Lifecycle::Active => State::Active,
            Lifecycle::Deprecated { ends_on, .. } if today >= *ends_on => State::Blocked,
            Lifecycle::Deprecated { .. } => State::Deprecated,
        }
    }

    pub fn blocked(&self, today: NaiveDate) -> bool {
        self.state(today) == State::Blocked
    }

    /// Only a draft or a blocked definition is deleted.
    pub fn deletable(&self, today: NaiveDate) -> bool {
        matches!(self.state(today), State::Experimental | State::Blocked)
    }

    /// A definition once published never goes back to a draft.
    pub fn may_become(&self, next: &Lifecycle) -> bool {
        !(matches!(next, Lifecycle::Experimental) && !matches!(self, Lifecycle::Experimental))
    }

    pub fn check(&self, field: &str) -> Result<(), FieldError> {
        if let Lifecycle::Deprecated {
            reason,
            replaced_by,
            ..
        } = self
        {
            if reason.trim().is_empty() {
                return Err((format!("{field}.reason"), FIELD_REQUIRED.into()));
            }
            if reason.chars().count() > REASON_MAX {
                return Err((
                    format!("{field}.reason"),
                    format!("{FIELD_MAX_LENGTH}:{REASON_MAX}"),
                ));
            }
            if replaced_by
                .as_deref()
                .is_some_and(|k| !schema::valid_key(k))
            {
                return Err((format!("{field}.replaced_by"), FIELD_INVALID.into()));
            }
        }
        Ok(())
    }
}

/// What a write may not do with a blocked definition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Retired {
    Type(String),
    Property(String),
}

/// Refuses an object of a blocked type, and a first value in a blocked property. Reading and
/// correcting stay possible: an object already there is updated, a value already there changes.
pub fn check_write(
    def: &ObjectTypeDef,
    old: Option<&Map<String, Value>>,
    props: &Map<String, Value>,
    today: NaiveDate,
) -> Result<(), Retired> {
    if old.is_none() && def.lifecycle.blocked(today) {
        return Err(Retired::Type(def.key.clone()));
    }
    let had = |k: &str| old.and_then(|o| o.get(k)).is_some_and(|v| !v.is_null());
    for p in def.properties.iter().filter(|p| p.lifecycle.blocked(today)) {
        if props.get(&p.key).is_some_and(|v| !v.is_null()) && !had(&p.key) {
            return Err(Retired::Property(p.key.clone()));
        }
    }
    Ok(())
}

/// What a person may not do to the life of a type and of its properties.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// The field of a published definition set back to a draft.
    Backwards(String),
    /// An active or deprecated property removed before its end date.
    StillActive(String),
}

/// Checks a change made by hand; a pack upgrade retires its properties itself. Every
/// property of a draft type is a draft.
pub fn check_change(
    old: &ObjectTypeDef,
    new: &ObjectTypeDef,
    today: NaiveDate,
) -> Result<(), Refusal> {
    if !old.lifecycle.may_become(&new.lifecycle) {
        return Err(Refusal::Backwards("lifecycle".into()));
    }
    for p in &old.properties {
        match new.properties.iter().position(|n| n.key == p.key) {
            Some(i) if !p.lifecycle.may_become(&new.properties[i].lifecycle) => {
                return Err(Refusal::Backwards(format!("properties.{i}.lifecycle")));
            }
            None if old.lifecycle != Lifecycle::Experimental && !p.lifecycle.deletable(today) => {
                return Err(Refusal::StillActive(p.key.clone()));
            }
            _ => {}
        }
    }
    Ok(())
}

/// A deprecated or blocked definition a flow names (D1447): told at deploy, never refused.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct DeprecatedUse {
    /// `type`, `property` (key `<type>.<property>`) or `link_type`.
    pub kind: String,
    pub key: String,
    #[cfg_attr(feature = "openapi", schema(value_type = String, format = Date))]
    pub ends_on: NaiveDate,
}

fn ends_on(l: &Lifecycle) -> Option<NaiveDate> {
    match l {
        Lifecycle::Deprecated { ends_on, .. } => Some(*ends_on),
        _ => None,
    }
}

/// What the nodes of a flow name among the deprecated definitions. A property counts when
/// one node names both its type and its key.
pub fn deprecated_in(
    nodes: &[Value],
    types: &[&ObjectTypeDef],
    links: &[&super::LinkTypeDef],
) -> Vec<DeprecatedUse> {
    use super::type_plan::mentions;
    let mut out = Vec::new();
    let mut seen = |kind: &str, key: String, ends_on: NaiveDate| {
        if !out
            .iter()
            .any(|u: &DeprecatedUse| u.kind == kind && u.key == key)
        {
            out.push(DeprecatedUse {
                kind: kind.into(),
                key,
                ends_on,
            });
        }
    };
    for n in nodes {
        for t in types.iter().filter(|t| mentions(n, &t.key)) {
            if let Some(d) = ends_on(&t.lifecycle) {
                seen("type", t.key.clone(), d);
            }
            for p in &t.properties {
                if let Some(d) = ends_on(&p.lifecycle).filter(|_| mentions(n, &p.key)) {
                    seen("property", format!("{}.{}", t.key, p.key), d);
                }
            }
        }
        for l in links.iter().filter(|l| mentions(n, &l.key)) {
            if let Some(d) = ends_on(&l.lifecycle) {
                seen("link_type", l.key.clone(), d);
            }
        }
    }
    out
}

/// Gives each definition of `def` (a type or link type, and its properties) that leaves
/// `lifecycle` out the one stored in `old`: a client that does not know the field changes no
/// state. A property new to the definition keeps the default.
pub fn keep_stored(def: &mut Value, old: &Lifecycle, old_props: &[(String, Lifecycle)]) {
    let fill = |o: &mut Map<String, Value>, l: &Lifecycle| {
        if !o.contains_key("lifecycle") {
            o.insert(
                "lifecycle".into(),
                serde_json::to_value(l).unwrap_or(Value::Null),
            );
        }
    };
    let Some(o) = def.as_object_mut() else {
        return;
    };
    fill(o, old);
    for p in o
        .get_mut("properties")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
    {
        let Some(p) = p.as_object_mut() else { continue };
        let key = p
            .get("key")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        if let Some((_, l)) = old_props.iter().find(|(k, _)| *k == key) {
            fill(p, l);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn day(s: &str) -> NaiveDate {
        s.parse().unwrap()
    }

    fn deprecated(ends_on: &str) -> Lifecycle {
        Lifecycle::Deprecated {
            reason: "replaced".into(),
            ends_on: day(ends_on),
            replaced_by: None,
        }
    }

    #[test]
    fn a_lifecycle_left_out_keeps_the_stored_one() {
        let mut def = json!({ "key": "site", "properties": [
            { "key": "old" }, { "key": "said", "lifecycle": { "state": "active" } }, { "key": "new" }
        ] });
        let props = [
            ("old".to_string(), deprecated("2027-01-31")),
            ("said".to_string(), Lifecycle::Experimental),
        ];
        keep_stored(&mut def, &Lifecycle::Experimental, &props);
        assert_eq!(def["lifecycle"], json!({ "state": "experimental" }));
        assert_eq!(def["properties"][0]["lifecycle"]["state"], "deprecated");
        assert_eq!(
            def["properties"][1]["lifecycle"],
            json!({ "state": "active" }),
            "said wins"
        );
        assert!(
            def["properties"][2].get("lifecycle").is_none(),
            "a new property keeps the default"
        );
    }

    #[test]
    fn a_deprecation_blocks_from_its_end_date() {
        let l = deprecated("2027-01-31");
        assert_eq!(l.state(day("2027-01-30")), State::Deprecated);
        assert_eq!(l.state(day("2027-01-31")), State::Blocked);
        assert!(!l.deletable(day("2027-01-30")));
        assert!(l.deletable(day("2027-02-01")));
        assert!(Lifecycle::Experimental.deletable(day("2027-01-01")));
        assert!(!Lifecycle::Active.deletable(day("2027-01-01")));
    }

    #[test]
    fn a_published_definition_never_goes_back_to_a_draft() {
        assert!(Lifecycle::Experimental.may_become(&Lifecycle::Active));
        assert!(!Lifecycle::Active.may_become(&Lifecycle::Experimental));
        assert!(!deprecated("2027-01-31").may_become(&Lifecycle::Experimental));
        assert!(deprecated("2027-01-31").may_become(&Lifecycle::Active));
    }

    #[test]
    fn a_deprecation_says_why() {
        let mut l = deprecated("2027-01-31");
        assert!(l.check("lifecycle").is_ok());
        if let Lifecycle::Deprecated { reason, .. } = &mut l {
            *reason = " ".into();
        }
        assert_eq!(l.check("lifecycle").unwrap_err().0, "lifecycle.reason");
    }

    #[test]
    fn an_active_definition_is_the_default_and_always_written() {
        let def: ObjectTypeDef =
            serde_json::from_value(json!({"key": "pump", "name": "Pump"})).unwrap();
        assert!(def.lifecycle.is_active());
        let l: Lifecycle = serde_json::from_value(
            json!({"state": "deprecated", "reason": "old", "ends_on": "2027-01-31"}),
        )
        .unwrap();
        assert_eq!(l.state(day("2027-01-31")), State::Blocked);
        // Written, so an update that leaves it out means "unchanged" (keep_stored).
        let written = serde_json::to_value(&def).unwrap();
        assert_eq!(written["lifecycle"], json!({ "state": "active" }));
    }

    #[test]
    fn a_flow_is_told_what_it_names_among_the_deprecated() {
        let pump: ObjectTypeDef = serde_json::from_value(json!({
            "key": "pump", "name": "Pump",
            "lifecycle": {"state": "deprecated", "reason": "old", "ends_on": "2027-01-31"},
            "properties": [
                {"key": "serial", "name": "Serial", "kind": "text",
                 "lifecycle": {"state": "deprecated", "reason": "old", "ends_on": "2027-01-15"}},
                {"key": "site", "name": "Site", "kind": "text"}
            ]
        }))
        .unwrap();
        let nodes = vec![
            json!({"type": "ontology_write", "object_type": "pump", "properties": {"site": "x"}}),
            json!({"type": "function", "func": "msg.serial = 1"}),
        ];
        let uses = deprecated_in(&nodes, &[&pump], &[]);
        assert_eq!(uses.len(), 1, "{uses:?}");
        assert_eq!(
            (uses[0].kind.as_str(), uses[0].key.as_str()),
            ("type", "pump")
        );
        let nodes = vec![json!({"object_type": "pump", "filters": [{"key": "serial"}]})];
        assert_eq!(deprecated_in(&nodes, &[&pump], &[]).len(), 2);
    }

    #[test]
    fn a_property_leaves_by_hand_only_as_a_draft_or_blocked() {
        let old: ObjectTypeDef = serde_json::from_value(json!({
            "key": "pump", "name": "Pump",
            "properties": [
                {"key": "serial", "name": "Serial", "kind": "text"},
                {"key": "draft", "name": "Draft", "kind": "text", "lifecycle": {"state": "experimental"}}
            ]
        }))
        .unwrap();
        let today = day("2027-02-01");
        let mut new = old.clone();
        new.properties.retain(|p| p.key != "draft");
        assert!(check_change(&old, &new, today).is_ok());
        new.properties.clear();
        assert_eq!(
            check_change(&old, &new, today),
            Err(Refusal::StillActive("serial".into()))
        );
        let mut back = old.clone();
        back.properties[0].lifecycle = Lifecycle::Experimental;
        assert_eq!(
            check_change(&old, &back, today),
            Err(Refusal::Backwards("properties.0.lifecycle".into()))
        );
        let mut draft = old.clone();
        draft.lifecycle = Lifecycle::Experimental;
        let mut empty = draft.clone();
        empty.properties.clear();
        assert!(check_change(&draft, &empty, today).is_ok());
        let mut blocked = old.clone();
        blocked.properties[0].lifecycle = deprecated("2027-01-01");
        let mut gone = blocked.clone();
        gone.properties.remove(0);
        assert!(check_change(&blocked, &gone, today).is_ok());
    }

    #[test]
    fn a_blocked_definition_takes_no_new_object_and_no_first_value() {
        let mut def: ObjectTypeDef = serde_json::from_value(json!({
            "key": "pump", "name": "Pump",
            "properties": [{"key": "serial", "name": "Serial", "kind": "text",
                "lifecycle": {"state": "deprecated", "reason": "old", "ends_on": "2027-01-01"}}]
        }))
        .unwrap();
        let today = day("2027-02-01");
        let new = json!({"serial": "A1"}).as_object().unwrap().clone();
        let empty = Map::new();
        assert_eq!(
            check_write(&def, None, &new, today),
            Err(Retired::Property("serial".into()))
        );
        assert!(check_write(&def, None, &empty, today).is_ok());
        // A value already there may be corrected.
        let old = json!({"serial": "A0"}).as_object().unwrap().clone();
        assert!(check_write(&def, Some(&old), &new, today).is_ok());
        def.lifecycle = deprecated("2027-01-01");
        assert_eq!(
            check_write(&def, None, &empty, today),
            Err(Retired::Type("pump".into()))
        );
        assert!(check_write(&def, Some(&old), &new, today).is_ok());
    }
}
