//! Clues that two objects of one type are one real entity (ontology-identity.md D1405). A type
//! declares them; the engine knows no trade. serde-only, wasm32-safe.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::schema::{valid_key, FieldError, PropertyDef, PropertyKind};
use crate::err_codes::FIELD_INVALID;

/// Most clues of one type.
pub const CLUES_MAX: usize = 16;

/// What a clue compares.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum ClueOn {
    /// The value of the property `key`: the same one, or two different ones (`against`).
    Property,
    /// One object that both are linked to by an open link of type `key`.
    Link,
    /// Close names: the titles of both, and those of what the link type `key` joins to them
    /// when it is given. It never finds a pair alone: it weighs one found by another clue.
    Name,
    /// Two distant places at the same time, through links of type `key` whose dates are both
    /// known.
    Place,
}

/// What a clue is worth.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum ClueWeight {
    /// Enough for a proposal.
    Strong,
    /// Two are needed for a proposal.
    Weak,
    /// Says that they are two entities: no proposal, whatever the others say.
    Against,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Clue {
    pub on: ClueOn,
    /// Property or link type; empty for `name` on the titles alone.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub key: String,
    pub weight: ClueWeight,
    /// Only the links that carry these attributes (`{kind: lives}`).
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    #[cfg_attr(feature = "openapi", schema(value_type = serde_json::Value))]
    pub only: Map<String, Value>,
}

impl Clue {
    /// The link type it reads, if any.
    pub fn link_type(&self) -> Option<&str> {
        (self.on != ClueOn::Property && !self.key.is_empty()).then_some(self.key.as_str())
    }
}

/// Checks the clues of a type against its properties. Its link types are known only to the
/// organization: they are checked when a flow that reads them is deployed.
pub fn check(clues: &[Clue], properties: &[PropertyDef]) -> Result<(), FieldError> {
    if clues.len() > CLUES_MAX {
        return Err(("clues".into(), FIELD_INVALID.into()));
    }
    for (i, c) in clues.iter().enumerate() {
        let bad = |part: &str| Err((format!("clues.{i}.{part}"), FIELD_INVALID.to_string()));
        let key_ok = match c.on {
            ClueOn::Property => properties.iter().any(|p| {
                p.key == c.key
                    && matches!(
                        p.kind,
                        PropertyKind::Text { .. }
                            | PropertyKind::Number { .. }
                            | PropertyKind::Date
                            | PropertyKind::Enum { .. }
                            | PropertyKind::Url
                            | PropertyKind::Ref { .. }
                    )
            }),
            ClueOn::Link | ClueOn::Place => valid_key(&c.key),
            ClueOn::Name => c.key.is_empty() || valid_key(&c.key),
        };
        if !key_ok {
            return bad("key");
        }
        let weight_ok = match c.on {
            ClueOn::Property => true,
            ClueOn::Link => c.weight != ClueWeight::Against,
            ClueOn::Name => c.weight == ClueWeight::Weak,
            ClueOn::Place => c.weight == ClueWeight::Against,
        };
        if !weight_ok {
            return bad("weight");
        }
        if !c.only.is_empty() && c.link_type().is_none() {
            return bad("only");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_clue_names_what_its_kind_can_read() {
        let props: Vec<PropertyDef> = serde_json::from_value(json!([
            {"key": "birth_date", "name": "Birth date", "kind": "date"},
            {"key": "location", "name": "Location", "kind": "geo_point"}
        ]))
        .unwrap();
        let field = |c: Value| {
            let clues = [serde_json::from_value(c).unwrap()];
            check(&clues, &props).err().map(|(f, _)| f)
        };
        let at = |f: &str| Some(format!("clues.0.{f}"));
        for ok in [
            json!({"on": "property", "key": "birth_date", "weight": "against"}),
            json!({"on": "link", "key": "drives", "weight": "weak"}),
            json!({"on": "name", "weight": "weak"}),
            json!({"on": "place", "key": "located_at", "weight": "against", "only": {"kind": "seen"}}),
        ] {
            assert_eq!(field(ok.clone()), None, "{ok}");
        }
        assert_eq!(
            field(json!({"on": "property", "key": "nope", "weight": "weak"})),
            at("key")
        );
        assert_eq!(
            field(json!({"on": "property", "key": "location", "weight": "weak"})),
            at("key")
        );
        assert_eq!(field(json!({"on": "link", "weight": "weak"})), at("key"));
        assert_eq!(
            field(json!({"on": "link", "key": "drives", "weight": "against"})),
            at("weight")
        );
        assert_eq!(
            field(json!({"on": "name", "weight": "strong"})),
            at("weight")
        );
        assert_eq!(
            field(json!({"on": "place", "key": "located_at", "weight": "weak"})),
            at("weight")
        );
        assert_eq!(
            field(json!({"on": "name", "weight": "weak", "only": {"a": 1}})),
            at("only")
        );
    }
}
