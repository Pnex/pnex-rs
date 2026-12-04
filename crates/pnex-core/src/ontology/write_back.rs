//! Write-back validated on PneX data (ontology.md D1069): an outbox consumer may carry a
//! write mapping. Once a person accepts a proposal on a mapped type, the server writes the
//! accepted values to the outside tool through a `rest` connector, with the calls the
//! mapping declares. DTOs, checks and the rendering of a declared call, wasm-safe.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::connectors::{clean_path, rest::pointer_ok};

/// Most mapped types of one consumer.
pub const TYPES_MAX: usize = 50;
/// Most mapped fields of one type.
pub const FIELDS_MAX: usize = 200;
/// Bytes of a declared body, as JSON.
pub const BODY_MAX_BYTES: usize = 16 * 1024;

/// Where a write-back stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum WriteBackState {
    #[default]
    Waiting,
    /// Claimed by a server, the call under way.
    Sending,
    Written,
    /// The outside record changed since PneX last wrote or read it: nothing written.
    Conflict,
    Failed,
}

impl WriteBackState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Waiting => "waiting",
            Self::Sending => "sending",
            Self::Written => "written",
            Self::Conflict => "conflict",
            Self::Failed => "failed",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        [
            Self::Waiting,
            Self::Sending,
            Self::Written,
            Self::Conflict,
            Self::Failed,
        ]
        .into_iter()
        .find(|k| k.as_str() == s)
    }
}

/// The write of one accepted proposal to one consumer's tool.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct WriteBackView {
    /// The consumer that carries the mapping.
    pub consumer: String,
    /// The outside system (`external_ids.system`).
    pub system: String,
    pub state: WriteBackState,
    /// Machine code of a conflict or a failure, never the tool's text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub updated_at: String,
}

/// One value a proposal changes: empty before (`null`) for a creation or an unset value.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ValueChange {
    pub key: String,
    #[cfg_attr(feature = "openapi", schema(value_type = Object))]
    pub before: Value,
    #[cfg_attr(feature = "openapi", schema(value_type = Object))]
    pub after: Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "UPPERCASE")]
pub enum WriteMethod {
    #[default]
    Post,
    Put,
    Patch,
}

/// A call the mapping declares: a path under the connector's base path and a JSON body
/// whose marks the server replaces (`$id`, `$fields`…).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct DeclaredCall {
    #[serde(default)]
    pub method: WriteMethod,
    pub path: String,
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(value_type = Object))]
    pub body: Value,
}

/// The call that reads the record's version, and where the version is in its answer.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct VersionCall {
    #[serde(flatten)]
    pub call: DeclaredCall,
    /// JSON pointer of the version in the answer (`/0/write_date`).
    pub pointer: String,
}

/// How an object with no outside identity becomes a record of the tool.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CreateMapping {
    /// A link type: the call is chosen by the type of the object at its other end, which
    /// must have an outside identity (`$linked_id`). Absent: by the object's own type.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
    pub calls: BTreeMap<String, DeclaredCall>,
    /// JSON pointer of the new record's id in the answer; absent = not kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id_pointer: Option<String>,
}

/// What one object type writes.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct TypeMapping {
    /// Pack property → field of the tool.
    #[serde(default)]
    pub fields: BTreeMap<String, String>,
    /// Updates a record that has an outside identity; needs `version`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update: Option<DeclaredCall>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<VersionCall>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub create: Option<CreateMapping>,
}

/// The write mapping of a consumer (D1069).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct WriteBack {
    /// A `rest` connector of the org.
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub connector: String,
    /// Key of the outside system in `external_ids` (`odoo`).
    pub system: String,
    pub types: BTreeMap<String, TypeMapping>,
}

fn key_ok(k: &str) -> bool {
    (1..=64).contains(&k.len())
        && k.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

fn field_ok(f: &str) -> bool {
    !f.is_empty() && f.len() <= 255 && f.chars().all(|c| c.is_ascii_graphic())
}

/// The marks a string of a body may be, whole. Anything else starting with `$` is refused,
/// so a typo never reaches the tool as text.
fn mark_ok(s: &str) -> bool {
    matches!(
        s,
        "$id" | "$id:number" | "$linked_id" | "$linked_id:number" | "$fields" | "$title"
    ) || s.strip_prefix("$prop.").is_some_and(key_ok)
}

fn body_ok(v: &Value) -> bool {
    match v {
        Value::String(s) => !s.starts_with('$') || mark_ok(s),
        Value::Array(a) => a.iter().all(body_ok),
        Value::Object(o) => o.values().all(body_ok),
        _ => true,
    }
}

impl DeclaredCall {
    fn violation(&self) -> bool {
        let path = self.path.replace("{id}", "x").replace("{linked_id}", "x");
        !clean_path(&path)
            || path.contains('{')
            || path.split('/').any(|s| s == "..")
            || !body_ok(&self.body)
            || self.body.to_string().len() > BODY_MAX_BYTES
    }
}

impl WriteBack {
    /// `(field, token)` of what is wrong.
    pub fn violation(&self) -> Option<(String, String)> {
        let bad = |f: String| Some((f, "invalid".to_string()));
        if uuid_like(&self.connector).is_none() {
            return bad("write_back.connector".into());
        }
        if !key_ok(&self.system) {
            return bad("write_back.system".into());
        }
        if self.types.is_empty() {
            return Some(("write_back.types".into(), "required".into()));
        }
        if self.types.len() > TYPES_MAX {
            return Some(("write_back.types".into(), format!("max_items:{TYPES_MAX}")));
        }
        for (t, m) in &self.types {
            let at = |f: &str| format!("write_back.types.{t}.{f}");
            if !key_ok(t) {
                return bad("write_back.types".into());
            }
            if m.fields.len() > FIELDS_MAX
                || m.fields.iter().any(|(k, f)| !key_ok(k) || !field_ok(f))
            {
                return bad(at("fields"));
            }
            match (&m.update, &m.version) {
                (Some(_), None) => return Some((at("version"), "required".into())),
                (Some(u), _) if u.violation() => return bad(at("update")),
                (_, Some(v)) if v.call.violation() || !pointer_ok(&v.pointer) => {
                    return bad(at("version"))
                }
                _ => {}
            }
            if let Some(c) = &m.create {
                if c.calls.is_empty()
                    || c.calls.keys().any(|k| !key_ok(k))
                    || c.calls.values().any(DeclaredCall::violation)
                    || c.link.as_deref().is_some_and(|l| !key_ok(l))
                    || c.id_pointer.as_deref().is_some_and(|p| !pointer_ok(p))
                {
                    return bad(at("create"));
                }
            }
            if m.update.is_none() && m.create.is_none() {
                return Some((at("update"), "required".into()));
            }
        }
        None
    }
}

fn uuid_like(s: &str) -> Option<()> {
    let hex = s.replace('-', "");
    (s.len() == 36 && hex.len() == 32 && hex.chars().all(|c| c.is_ascii_hexdigit())).then_some(())
}

/// What the marks of a call stand for.
#[derive(Debug, Clone, Default)]
pub struct Marks {
    pub id: Option<String>,
    pub linked_id: Option<String>,
    /// Field of the tool → value, for the accepted values that have a field.
    pub fields: Map<String, Value>,
    pub title: String,
    pub props: Map<String, Value>,
}

use crate::err_codes::{
    WRITE_BACK_NOT_A_NUMBER as NOT_A_NUMBER, WRITE_BACK_NO_EXTERNAL_ID as NO_ID,
};

impl Marks {
    fn id(&self, linked: bool) -> Result<&str, &'static str> {
        match linked {
            true => self.linked_id.as_deref(),
            false => self.id.as_deref(),
        }
        .ok_or(NO_ID)
    }

    fn mark(&self, s: &str) -> Result<Value, &'static str> {
        let number = |t: &str| t.parse::<i64>().map(Value::from).map_err(|_| NOT_A_NUMBER);
        Ok(match s {
            "$id" => self.id(false)?.into(),
            "$linked_id" => self.id(true)?.into(),
            "$id:number" => number(self.id(false)?)?,
            "$linked_id:number" => number(self.id(true)?)?,
            "$fields" => Value::Object(self.fields.clone()),
            "$title" => self.title.clone().into(),
            _ => match s.strip_prefix("$prop.") {
                Some(k) => self.props.get(k).cloned().unwrap_or(Value::Null),
                None => s.into(),
            },
        })
    }

    /// The body with its marks replaced.
    pub fn body(&self, v: &Value) -> Result<Value, &'static str> {
        Ok(match v {
            Value::String(s) if s.starts_with('$') => self.mark(s)?,
            Value::Array(a) => {
                Value::Array(a.iter().map(|x| self.body(x)).collect::<Result<_, _>>()?)
            }
            Value::Object(o) => Value::Object(
                o.iter()
                    .map(|(k, x)| Ok((k.clone(), self.body(x)?)))
                    .collect::<Result<_, &'static str>>()?,
            ),
            other => other.clone(),
        })
    }

    /// The path with `{id}` and `{linked_id}` replaced, each percent-encoded as one segment.
    pub fn path(&self, p: &str) -> Result<String, &'static str> {
        let mut out = p.to_string();
        if out.contains("{id}") {
            out = out.replace("{id}", &segment(self.id(false)?));
        }
        if out.contains("{linked_id}") {
            out = out.replace("{linked_id}", &segment(self.id(true)?));
        }
        Ok(out)
    }
}

/// Percent-encodes everything but the unreserved characters: an id never adds a segment.
fn segment(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn odoo() -> WriteBack {
        serde_json::from_value(json!({
            "connector": "6f1c0a52-0000-4000-8000-000000000001",
            "system": "odoo",
            "types": {
                "opportunity": {
                    "fields": { "name": "name" },
                    "version": { "method": "POST", "path": "/json/2/crm.lead/read",
                        "body": { "ids": ["$id:number"], "fields": ["write_date"] },
                        "pointer": "/0/write_date" },
                    "update": { "path": "/json/2/crm.lead/write",
                        "body": { "ids": ["$id:number"], "vals": "$fields" } }
                },
                "activity": { "create": { "link": "activity_on", "id_pointer": "/0",
                    "calls": { "opportunity": { "path": "/json/2/crm.lead/message_post",
                        "body": { "ids": ["$linked_id:number"], "body": "$prop.content" } } } } }
            }
        }))
        .unwrap()
    }

    #[test]
    fn a_mapping_is_checked() {
        assert_eq!(odoo().violation(), None);
        let mut m = odoo();
        m.types.get_mut("opportunity").unwrap().version = None;
        assert_eq!(
            m.violation().unwrap().0,
            "write_back.types.opportunity.version"
        );
        // An unknown mark, a path out of the base and a smuggled host are refused.
        for (path, body) in [
            ("/x", json!({ "a": "$secret" })),
            ("/a/../b", json!({})),
            ("//evil.example.org/x", json!({})),
            ("/x/{other}", json!({})),
        ] {
            let mut m = odoo();
            m.types.get_mut("opportunity").unwrap().update = Some(DeclaredCall {
                method: WriteMethod::Post,
                path: path.into(),
                body,
            });
            assert!(m.violation().is_some(), "{path}");
        }
        let mut m = odoo();
        m.system = "Odoo!".into();
        assert!(m.violation().is_some());
    }

    #[test]
    fn marks_are_replaced() {
        let mut fields = Map::new();
        fields.insert("name".into(), json!("Deal"));
        let mut props = Map::new();
        props.insert("content".into(), json!("Summary"));
        let marks = Marks {
            id: Some("42".into()),
            linked_id: Some("a/b".into()),
            fields,
            title: "T".into(),
            props,
        };
        let body = json!({ "ids": ["$id:number"], "vals": "$fields", "body": "$prop.content",
                           "missing": "$prop.other", "keep": "text", "n": 3 });
        assert_eq!(
            marks.body(&body).unwrap(),
            json!({ "ids": [42], "vals": { "name": "Deal" }, "body": "Summary",
                    "missing": null, "keep": "text", "n": 3 })
        );
        assert_eq!(
            marks.path("/r/{linked_id}/notes").unwrap(),
            "/r/a%2Fb/notes"
        );
        assert_eq!(marks.body(&json!("$linked_id:number")), Err(NOT_A_NUMBER));
        let none = Marks::default();
        assert_eq!(none.body(&json!(["$id"])), Err(NO_ID));
    }
}
