//! Named queries of a pack (pipelines.md D948): a read-only `SELECT`
//! with typed parameters, run like any analysis query (D825, D826) under
//! the caller's rights. A value never becomes SQL: it is checked against
//! its type, then written as a literal (a text quoted, its quotes doubled).
//! A query that names a connector runs there instead ([`external`]).

pub mod external;
pub mod node;
pub mod tsql;

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use external::{GraphqlRequest, HttpMethod, HttpRequest, QueryKind, QueryMode, QueryPaging};

/// Parameters of one query at most.
pub const PARAMS_MAX: usize = 12;
/// Longest text value.
pub const TEXT_MAX: usize = 500;
/// Bytes of a `json` value.
pub const JSON_MAX: usize = 256 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum ParamKind {
    Text,
    Integer,
    Number,
    /// `YYYY-MM-DD`.
    Date,
    /// RFC 3339, written in UTC.
    Timestamp,
    Uuid,
    /// One of `values`.
    Choice,
    /// Any JSON, a long text included: a whole value of a JSON body or of the GraphQL
    /// variables, or its JSON text in a question on the Tables of the org. Nowhere else.
    Json,
    /// The name of a Table, in a question on the Tables of the org and nowhere else
    /// (D1374). The engine checks the rights of the caller on it, as if it were written.
    Table,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct NamedParam {
    pub name: String,
    #[serde(rename = "type")]
    pub kind: ParamKind,
    /// `choice`: the values allowed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub values: Vec<String>,
    /// Absent: the query reads `NULL`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub optional: bool,
    /// The value used when the caller gives none. Refused with `optional`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(value_type = Option<Object>))]
    pub default: Option<Value>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct NamedQuery {
    /// Of a pack's query; the org's own have an id instead.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub key: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub names: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub params: Vec<NamedParam>,
    /// The collection it lives in: the id of one of the org's, or the key of its pack
    /// (D1290). Kept on the request, never in a version.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub collection: String,
    /// Where the lists show it inside its collection, `v4/CI` (D1233). Display only.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub folder: String,
    /// Name of the connector it runs on; empty = the Tables of the org.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub connector: String,
    #[serde(default, skip_serializing_if = "QueryKind::is_sql")]
    pub kind: QueryKind,
    #[serde(default, skip_serializing_if = "QueryMode::is_read")]
    pub mode: QueryMode,
    /// `sql`: `SELECT … {{param}} …`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sql: String,
    /// `http`: the call.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<HttpRequest>,
    /// `graphql`: the document and its variables.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub graphql: Option<GraphqlRequest>,
    /// `mongodb`: the collection and its aggregation pipeline.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mongodb: Option<crate::connectors::mongo::MongoQuery>,
    /// `elasticsearch`: the index and its search, on Elasticsearch or OpenSearch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elasticsearch: Option<crate::connectors::search::SearchQuery>,
    /// `http`, `graphql`: JSON pointer to the array of rows; empty = the body.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub records: String,
    /// Replaces the paging of the connector as a whole (D1234).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paging: Option<QueryPaging>,
}

/// A run of a named query: its parameter values.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NamedQueryRun {
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(value_type = Object))]
    pub params: serde_json::Map<String, Value>,
    /// As in an analysis query: the caller's own recent run of the same
    /// text answers instead (live blocks).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_age_secs: Option<u32>,
}

/// A named query of an installed pack.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NamedQueryView {
    pub pack: String,
    #[serde(flatten)]
    pub query: NamedQuery,
}

/// A query an org can run on a connector: its own, or one of an installed pack.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NamedRequestView {
    /// A UUID, or `<pack>.<key>` for a pack's query.
    pub id: String,
    /// The pack it comes from; the org copies it to change it (D1169).
    pub pack: Option<String>,
    /// The latest version of an org's query; a pack's follows its pack (D1163).
    pub version: Option<i32>,
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub updated_at: Option<String>,
    /// Flows whose latest version plays it; filled in lists only.
    #[serde(default)]
    pub flows: i64,
    #[serde(flatten)]
    pub query: NamedQuery,
}

/// One saved version of an org's query.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NamedRequestVersion {
    pub version: i32,
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub created_at: String,
    /// Who wrote this version, and its review (ontology.md D1066).
    pub provenance: crate::provenance::Provenance,
    pub definition: NamedQuery,
}

/// The next version of an org's query, on the one that was read.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NamedRequestUpdate {
    pub expected_version: i32,
    pub definition: NamedQuery,
}

/// Moves a query to another folder, without a new version (D1233).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NamedRequestFolder {
    pub folder: String,
}

/// Copies a pack's query into the org (D1169).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NamedRequestCopy {
    /// `<pack>.<key>`.
    pub id: String,
    /// Name of the copy; absent = the name of the pack's query.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Collection of the org it goes to; absent = the one named like the pack, made if
    /// missing (D1290).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collection: Option<String>,
}

/// One try of a saved query (D1166).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NamedRequestTest {
    /// Absent = the latest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<i32>,
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(value_type = Object))]
    pub params: serde_json::Map<String, Value>,
    /// `next` of the read before, with the same values.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
    /// Required by an `http` or `graphql` write: the call leaves for good.
    #[serde(default)]
    pub confirm: bool,
    /// Another connector of the org than the one the request names (D1291).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connector: Option<String>,
}

/// A collection of named requests (D1290): one of the org's, or a pack's.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NamedRequestCollection {
    /// A UUID, or the key of the pack.
    pub id: String,
    /// The pack it comes from: its requests follow the pack, read only.
    pub pack: Option<String>,
    pub name: String,
    /// A pack's name by language.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub names: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    pub requests: i64,
    /// Names of the connectors of the org that serve it (D1292).
    pub connectors: Vec<String>,
    /// Flows whose latest version plays one of its requests.
    pub flows: i64,
    /// To send back as `expected_revision` to change it (api.md D1569).
    #[serde(default)]
    pub revision: String,
}

/// An API of the catalogue (connector-catalog.md D1324): requests written from its OpenAPI
/// document, not yet tried on the real service.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ApiService {
    pub key: String,
    pub name: String,
    /// Empty: each org has its own server, so adding it asks for the address.
    pub host: String,
    pub auth: crate::connectors::RestAuth,
    pub requests: i64,
    /// The org uses it: its collection is `api.<key>`.
    pub added: bool,
}

/// What an org says to add an API.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct ApiServiceAdd {
    /// The host of the org's own server; required when the API names none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    /// The user name, or the OAuth2 client id; required with `basic` and
    /// `oauth2_client_credentials`. The secret goes on the connector.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
}

/// The name and the description of a collection of the org.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct NamedRequestCollectionInput {
    pub name: String,
    #[serde(default)]
    pub description: String,
}

/// What a query gave.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NamedRequestResult {
    #[cfg_attr(feature = "openapi", schema(value_type = Vec<Object>))]
    pub rows: Vec<Value>,
    /// Rows are left at the source (D1235).
    pub truncated: bool,
    /// Opaque, goes into `after`; absent when the source cannot resume.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
    /// HTTP status of the last call.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    /// Rows a SQL write touched.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub affected: Option<u64>,
    /// A test of a SQL write: everything was undone.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub rolled_back: bool,
    pub duration_ms: u64,
}

/// What is wrong with the declaration of these parameters.
pub(crate) fn param_violations(params: &[NamedParam]) -> Vec<String> {
    let mut out = Vec::new();
    if params.len() > PARAMS_MAX {
        out.push(format!("params max_items:{PARAMS_MAX}"));
    }
    for p in params {
        if !name_ok(&p.name) {
            out.push(format!("params.{} invalid", p.name));
        }
        if (p.kind == ParamKind::Choice) == p.values.is_empty() {
            out.push(format!("params.{} values", p.name));
        }
        if p.default
            .as_ref()
            .is_some_and(|d| p.optional || checked(p, d).is_none())
        {
            out.push(format!("params.{} default", p.name));
        }
    }
    out
}

pub fn name_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.starts_with(|c: char| c.is_ascii_lowercase())
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// The names written `{{name}}` in a text.
pub(crate) fn placeholders(sql: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = sql;
    while let Some(i) = rest.find("{{") {
        let after = &rest[i + 2..];
        let Some(j) = after.find("}}") else { break };
        out.push(after[..j].trim());
        rest = &after[j + 2..];
    }
    out
}

impl NamedRequestView {
    /// Whether every word of `term` is in its name, folder, connector, path or
    /// description, accents and case aside. An empty term keeps everything.
    pub fn matches(&self, term: &str) -> bool {
        let q = &self.query;
        let path = q.request.as_ref().map_or("", |r| r.path.as_str());
        let text = crate::fold::fold(&format!(
            "{} {} {} {} {} {}",
            q.name,
            q.names.values().cloned().collect::<Vec<_>>().join(" "),
            q.folder,
            q.connector,
            path,
            q.description
        ));
        crate::fold::fold_words(term)
            .iter()
            .all(|w| text.contains(w.as_str()))
    }
}

impl NamedQuery {
    /// Whether it asks the Tables of the org, not an outside system (D1240).
    pub fn on_tables(&self) -> bool {
        self.connector.is_empty()
    }

    /// What is wrong with a shipped query, as `field token`.
    pub fn violations(&self) -> Vec<String> {
        let mut out = self.saved_violations();
        if !name_ok(&self.key) {
            out.push("key invalid".into());
        }
        // A pack's query lives in its pack.
        if !self.collection.is_empty() {
            out.push("collection not_allowed".into());
        }
        out
    }

    /// As [`Self::violations`], for a query an org saves: it has no key.
    pub fn saved_violations(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.name.trim().is_empty() || self.name.len() > 255 {
            out.push("name invalid".into());
        }
        if !folder_ok(&self.folder) {
            out.push("folder invalid".into());
        }
        out.extend(param_violations(&self.params));
        if self.connector.is_empty() {
            let sql = self.sql.trim_start().to_ascii_lowercase();
            if self.kind != QueryKind::Sql || self.mode != QueryMode::Read {
                out.push("connector required".into());
            } else if !sql.starts_with("select") && !sql.starts_with("with") {
                out.push("sql select_only".into());
            }
        }
        self.external_violations(&mut out);
        for p in self.params.iter().filter(|p| p.kind == ParamKind::Table) {
            if !self.on_tables() || p.optional {
                out.push(format!("params.{} table_param", p.name));
            }
        }
        for (field, text) in self.templates() {
            for n in placeholders(text) {
                match self.params.iter().find(|p| p.name == n) {
                    None => out.push(format!("{field} unknown_param:{n}")),
                    Some(p)
                        if p.kind == ParamKind::Json
                            // On Tables it is a quoted text, for one longer than `text` takes.
                            && !(field == "sql" && self.on_tables())
                            // In a form, its JSON text, encoded as any field (D1285).
                            && !matches!(
                                field,
                                "request.body"
                                    | "request.form"
                                    | "graphql.variables"
                                    | "mongodb.pipeline"
                                    | "elasticsearch.search"
                            ) =>
                    {
                        out.push(format!("{field} json_param:{n}"));
                    }
                    Some(_) => {}
                }
            }
        }
        out
    }

    /// The names written `{{name}}` that no parameter declares, in order.
    pub fn undeclared(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for (_, text) in self.templates() {
            for n in placeholders(text) {
                if name_ok(n)
                    && !self.params.iter().any(|p| p.name == n)
                    && !out.iter().any(|o| o == n)
                {
                    out.push(n.into());
                }
            }
        }
        out
    }

    /// Each parameter with its checked value, in the order they are declared:
    /// the one given, else the default, else `None` for an optional one.
    /// `Err((param, token))` on the first value refused.
    pub fn values(
        &self,
        given: &serde_json::Map<String, Value>,
    ) -> Result<Vec<(&NamedParam, Option<String>)>, (String, String)> {
        if let Some(k) = given
            .keys()
            .find(|k| !self.params.iter().any(|p| &p.name == *k))
        {
            return Err((k.clone(), "unknown".into()));
        }
        self.params
            .iter()
            .map(|p| {
                let given = given.get(&p.name).filter(|v| !v.is_null());
                match given.or(p.default.as_ref()) {
                    None if p.optional => Ok((p, None)),
                    None => Err((p.name.clone(), "required".into())),
                    Some(v) => checked(p, v)
                        .map(|t| (p, Some(t)))
                        .ok_or_else(|| (p.name.clone(), "invalid".into())),
                }
            })
            .collect()
    }

    /// The text with each `{{param}}` as a literal of its checked value.
    /// `Err((param, token))` on the first value refused.
    pub fn filled(
        &self,
        given: &serde_json::Map<String, Value>,
    ) -> Result<String, (String, String)> {
        let literals: BTreeMap<&str, String> = self
            .values(given)?
            .into_iter()
            .map(|(p, v)| (p.name.as_str(), literal(p, v)))
            .collect();
        substitute(&self.sql, |name| literals.get(name).cloned())
    }
}

impl NamedQuery {
    /// `text` with the checked values as they are, for a source that takes separate words
    /// and no language. An optional one left out is refused: a shorter key reads more.
    pub fn plain(
        &self,
        text: &str,
        given: &serde_json::Map<String, Value>,
    ) -> Result<String, (String, String)> {
        let values = self.values(given)?;
        substitute(text, |name| {
            let (_, v) = values.iter().find(|(p, _)| p.name == name)?;
            v.clone()
        })
    }
}

/// `text` with each `{{name}}` replaced by what `value` gives for it.
fn substitute(
    text: &str,
    mut value: impl FnMut(&str) -> Option<String>,
) -> Result<String, (String, String)> {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find("{{") {
        let after = &rest[i + 2..];
        let Some(j) = after.find("}}") else { break };
        out.push_str(&rest[..i]);
        let name = after[..j].trim();
        out.push_str(&value(name).ok_or_else(|| (name.to_string(), "unknown".to_string()))?);
        rest = &after[j + 2..];
    }
    out.push_str(rest);
    Ok(out)
}

/// Five levels and 200 characters at most, no blank level.
pub fn folder_ok(f: &str) -> bool {
    f.is_empty()
        || (f.chars().count() <= 200
            && !f.chars().any(char::is_control)
            && f.split('/').count() <= 5
            && f.split('/').all(|l| !l.is_empty() && l == l.trim()))
}

fn quoted(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// The value as canonical text, when it has the type of its parameter.
fn checked(p: &NamedParam, v: &Value) -> Option<String> {
    if p.kind == ParamKind::Json {
        return Some(v.to_string()).filter(|t| t.len() <= JSON_MAX);
    }
    let text = match v {
        Value::String(s) => s.trim().to_string(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        _ => return None,
    };
    match p.kind {
        ParamKind::Text => (text.chars().count() <= TEXT_MAX
            && !text.chars().any(char::is_control))
        .then_some(text),
        ParamKind::Integer => text.parse::<i64>().ok().map(|n| n.to_string()),
        ParamKind::Number => text
            .parse::<f64>()
            .ok()
            .filter(|n| n.is_finite())
            .map(|n| format!("{n:?}")),
        ParamKind::Date => chrono::NaiveDate::parse_from_str(&text, "%Y-%m-%d")
            .ok()
            .map(|d| d.to_string()),
        ParamKind::Timestamp => chrono::DateTime::parse_from_rfc3339(&text).ok().map(|t| {
            t.with_timezone(&chrono::Utc)
                .format("%Y-%m-%dT%H:%M:%S%.6fZ")
                .to_string()
        }),
        ParamKind::Uuid => uuid::Uuid::parse_str(&text).ok().map(|u| u.to_string()),
        ParamKind::Choice => p.values.contains(&text).then_some(text),
        ParamKind::Table => {
            (!text.is_empty() && text.len() <= 255 && !text.chars().any(char::is_control))
                .then_some(text)
        }
        ParamKind::Json => None,
    }
}

/// A checked value as a SQL literal.
fn literal(p: &NamedParam, v: Option<String>) -> String {
    let Some(text) = v else {
        return "NULL".into();
    };
    match p.kind {
        ParamKind::Integer | ParamKind::Number => text,
        ParamKind::Date => format!("DATE '{text}'"),
        ParamKind::Timestamp => format!("TIMESTAMP '{}'", text.trim_end_matches('Z')),
        ParamKind::Table => format!("\"{}\"", text.replace('"', "\"\"")),
        ParamKind::Text | ParamKind::Uuid | ParamKind::Choice | ParamKind::Json => quoted(&text),
    }
}

/// The rows of a result of `/analysis` (`columns`, `types`, `rows` as text): each one an
/// object, a number and a boolean as such.
pub fn typed_rows(found: &Value) -> Vec<Value> {
    let list = |k: &str| found[k].as_array().cloned().unwrap_or_default();
    let (columns, types) = (list("columns"), list("types"));
    list("rows")
        .iter()
        .map(|row| {
            columns
                .iter()
                .enumerate()
                .filter_map(|(i, c)| Some((c.as_str()?.to_string(), cell(&row[i], types.get(i)))))
                .collect::<serde_json::Map<_, _>>()
                .into()
        })
        .collect()
}

fn cell(v: &Value, kind: Option<&Value>) -> Value {
    let typed = match (v.as_str(), kind.and_then(Value::as_str)) {
        (Some(t), Some("integer")) => t.parse::<i64>().ok().map(Value::from),
        // Not a number stays text: JSON has none.
        (Some(t), Some("number")) => {
            let n = t.parse::<f64>().ok().filter(|n| n.is_finite());
            n.map(Value::from)
        }
        (Some(t), Some("boolean")) => t.parse::<bool>().ok().map(Value::from),
        _ => None,
    };
    typed.unwrap_or_else(|| v.clone())
}

#[cfg(test)]
mod tests {

    #[test]
    fn a_search_finds_a_request_by_any_word_of_it() {
        let view = NamedRequestView {
            id: "gitlab.pipelines".into(),
            pack: Some("gitlab".into()),
            version: None,
            updated_at: None,
            flows: 0,
            query: NamedQuery {
                name: "Pipelines d'un projet".into(),
                folder: "v4/CI".into(),
                connector: "gitlab".into(),
                request: Some(HttpRequest {
                    path: "/projects/{{project}}/pipelines".into(),
                    ..Default::default()
                }),
                ..Default::default()
            },
        };
        assert!(view.matches(""));
        assert!(view.matches("PIPELINES projet"));
        assert!(view.matches("ci gitlab"));
        assert!(view.matches("projects/"));
        assert!(!view.matches("pipelines jira"));
    }

    use super::*;
    use serde_json::json;

    fn query() -> NamedQuery {
        serde_json::from_value(json!({
            "key": "bars", "name": "Bars",
            "params": [
                {"name": "instrument", "type": "text"},
                {"name": "at", "type": "timestamp"},
                {"name": "limit", "type": "integer", "optional": true},
                {"name": "side", "type": "choice", "values": ["buy", "sell"], "optional": true}
            ],
            "sql": "SELECT * FROM bars WHERE instrument = {{instrument}} AND ts <= {{at}} AND ({{side}} IS NULL OR side = {{side}}) LIMIT {{limit}}"
        }))
        .unwrap()
    }

    #[test]
    fn values_become_literals_never_sql() {
        let q = query();
        assert!(q.violations().is_empty(), "{:?}", q.violations());
        let sql = q
            .filled(
                json!({"instrument": "x' OR '1'='1", "at": "2026-01-02T03:04:05+01:00"})
                    .as_object()
                    .unwrap(),
            )
            .unwrap();
        assert!(sql.contains("instrument = 'x'' OR ''1''=''1'"), "{sql}");
        assert!(
            sql.contains("ts <= TIMESTAMP '2026-01-02T02:04:05.000000'"),
            "{sql}"
        );
        assert!(sql.ends_with("LIMIT NULL"), "{sql}");
        let bad = |v: Value| q.filled(v.as_object().unwrap()).unwrap_err();
        assert_eq!(bad(json!({"at": "2026-01-01T00:00:00Z"})).1, "required");
        assert_eq!(
            bad(json!({"instrument": "a", "at": "yesterday"})).1,
            "invalid"
        );
        assert_eq!(
            bad(json!({"instrument": "a", "at": "2026-01-01T00:00:00Z", "limit": "1; DROP"})).1,
            "invalid"
        );
        assert_eq!(
            bad(json!({"instrument": "a", "at": "2026-01-01T00:00:00Z", "side": "hold"})).1,
            "invalid"
        );
        assert_eq!(
            bad(json!({"instrument": "a", "at": "2026-01-01T00:00:00Z", "x": 1})).0,
            "x"
        );
    }

    #[test]
    fn a_table_is_a_name_never_sql() {
        let mut q: NamedQuery = serde_json::from_value(json!({
            "key": "find", "name": "Find",
            "params": [{"name": "source", "type": "table"}],
            "sql": "SELECT * FROM {{source}} LIMIT 5"
        }))
        .unwrap();
        assert!(q.violations().is_empty(), "{:?}", q.violations());
        let fill = |q: &NamedQuery, v: Value| q.filled(v.as_object().unwrap());
        assert_eq!(
            fill(&q, json!({"source": "a\" JOIN secrets --"})).unwrap(),
            "SELECT * FROM \"a\"\" JOIN secrets --\" LIMIT 5"
        );
        assert!(fill(&q, json!({"source": ""})).is_err());
        // An outside system has no Table of the org, and no Table is not a Table.
        q.params[0].optional = true;
        assert_eq!(q.violations(), ["params.source table_param"]);
        q.params[0].optional = false;
        q.connector = "erp".into();
        assert!(q
            .violations()
            .contains(&"params.source table_param".to_string()));
    }

    #[test]
    fn json_is_a_quoted_text_on_tables_only() {
        let mut q: NamedQuery = serde_json::from_value(json!({
            "key": "find", "name": "Find",
            "params": [{"name": "error", "type": "json"}],
            "sql": "SELECT {{error}} AS e"
        }))
        .unwrap();
        assert!(q.violations().is_empty(), "{:?}", q.violations());
        let sql = q.filled(json!({"error": "a' OR 1=1 --\nb"}).as_object().unwrap());
        assert_eq!(sql.unwrap(), r#"SELECT '"a'' OR 1=1 --\nb"' AS e"#);
        q.connector = "erp".into();
        assert!(q.violations().contains(&"sql json_param:error".to_string()));
    }

    #[test]
    fn a_query_names_only_its_params() {
        let mut q = query();
        q.sql = "DELETE FROM bars WHERE x = {{nope}}".into();
        let v = q.violations();
        assert!(v.contains(&"sql select_only".to_string()), "{v:?}");
        assert!(v.contains(&"sql unknown_param:nope".to_string()), "{v:?}");
    }

    #[test]
    fn a_cell_keeps_its_type() {
        let found = json!({
            "columns": ["n", "x", "ok", "code", "none"],
            "types": ["integer", "number", "boolean", "text", "integer"],
            "rows": [["7", "1.5", "true", "007", null], ["8", "NaN", "false", "1", "2"]]
        });
        assert_eq!(
            typed_rows(&found),
            vec![
                json!({"n": 7, "x": 1.5, "ok": true, "code": "007", "none": null}),
                json!({"n": 8, "x": "NaN", "ok": false, "code": "1", "none": 2}),
            ]
        );
    }
}
