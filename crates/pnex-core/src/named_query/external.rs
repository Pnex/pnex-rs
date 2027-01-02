//! A named query on a connector (connectors.md D1160–D1170, D1232–D1236): the shape of
//! the call, and its parameters written where each place needs them. An outside SQL
//! gets bound values, a path percent-encoded ones, a JSON body typed ones. Pure logic
//! only: the server owns the connection.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{placeholders, substitute, NamedParam, NamedQuery, ParamKind};
use crate::connectors::mongo::Node;
use crate::connectors::search::Search;
use crate::connectors::{clean_path, rest, rest::Paging, rest::RestQuery};

/// Bytes of a SQL text, a GraphQL document or a body template.
pub const TEMPLATE_MAX: usize = 64 * 1024;

/// What a `write` SQL may start with.
const WRITE_VERBS: [&str; 7] = [
    "insert", "update", "delete", "merge", "replace", "with", "select",
];

type Given = serde_json::Map<String, Value>;
/// `(param, token)` of the value refused.
type Refused = (String, String);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum QueryKind {
    #[default]
    Sql,
    Http,
    Graphql,
    /// An aggregation pipeline, read only (D1633).
    Mongodb,
    /// A JSON search, read only (D1635).
    Elasticsearch,
}

impl QueryKind {
    pub(super) fn is_sql(&self) -> bool {
        *self == Self::Sql
    }
}

/// What the query does at the other end (D1164).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum QueryMode {
    #[default]
    Read,
    Write,
}

impl QueryMode {
    pub(super) fn is_read(&self) -> bool {
        *self == Self::Read
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum HttpMethod {
    #[default]
    Get,
    Post,
    Put,
    Patch,
    Delete,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct HttpRequest {
    #[serde(default)]
    pub method: HttpMethod,
    /// Appended to the connector's base path: no scheme, no host. Empty: that path.
    #[serde(default)]
    pub path: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub query: BTreeMap<String, String>,
    /// Fixed headers, never a secret.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
    /// A string worth exactly `"{{param}}"` takes the typed value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(value_type = Option<Object>))]
    pub body: Option<Value>,
    /// Fields of a form body, for a service that refuses JSON (D1285). A field whose
    /// parameter is left out is not sent. Never with `body`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub form: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct GraphqlRequest {
    /// Appended to the connector's base path, when the service has its GraphQL
    /// address beside its REST one. Fixed.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub path: String,
    /// One operation. Its values go through `variables` only.
    pub query: String,
    #[serde(default, skip_serializing_if = "serde_json::Map::is_empty")]
    #[cfg_attr(feature = "openapi", schema(value_type = Object))]
    pub variables: serde_json::Map<String, Value>,
}

/// `50` or `"{{size}}"`.
#[cfg(feature = "openapi")]
fn size_schema() -> utoipa::openapi::schema::Schema {
    use utoipa::openapi::schema::{ObjectBuilder, SchemaType, Type};
    ObjectBuilder::new()
        .schema_type(SchemaType::Array(vec![Type::Integer, Type::String]))
        .description(Some("A number, or `{{param}}` on an integer parameter."))
        .build()
        .into()
}

/// How a paged read asks for its pages: on a query, or as the default of a connector.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct QueryPaging {
    #[serde(default)]
    pub paging: Paging,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub page_param: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub size_param: String,
    /// A number, or `"{{param}}"` on an integer parameter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(schema_with = size_schema))]
    pub page_size: Option<Value>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub cursor_pointer: String,
    /// GraphQL: the variable that takes the cursor.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub cursor_param: String,
    /// As `page_size`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(schema_with = size_schema))]
    pub max_pages: Option<Value>,
    /// Number of the first page of `page` paging: 1 by default (D1571).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_page: Option<u32>,
}

impl QueryPaging {
    /// What is wrong with a paging without parameters, the default of a connector.
    pub fn check(&self) -> Option<&'static str> {
        match self.onto(RestQuery::default(), &|_| None) {
            Ok(q) => q.check(),
            Err(_) => Some("page_size and max_pages are positive numbers"),
        }
    }

    /// `base` with this paging, its sizes read through `value`.
    fn onto(
        &self,
        base: RestQuery,
        value: &dyn Fn(&str) -> Option<String>,
    ) -> Result<RestQuery, Refused> {
        let size = |field: &str, v: &Option<Value>| -> Result<Option<u32>, Refused> {
            let Some(v) = v else { return Ok(None) };
            let name = token(v);
            let text = match name {
                Some(n) => value(n),
                None => v.as_u64().map(|n| n.to_string()),
            };
            text.and_then(|t| t.parse().ok())
                .filter(|n| *n > 0)
                .map(Some)
                .ok_or_else(|| (name.unwrap_or(field).to_string(), "invalid".into()))
        };
        Ok(RestQuery {
            paging: self.paging,
            page_param: self.page_param.clone(),
            size_param: self.size_param.clone(),
            page_size: size("page_size", &self.page_size)?,
            cursor_pointer: self.cursor_pointer.clone(),
            cursor_param: self.cursor_param.clone(),
            max_pages: size("max_pages", &self.max_pages)?,
            first_page: self.first_page,
            ..base
        })
    }
}

/// A SQL text ready for the driver, with its values in the order it binds them.
#[derive(Debug, Clone, PartialEq)]
pub struct BoundSql {
    pub text: String,
    pub values: Vec<(ParamKind, Option<String>)>,
}

/// A call ready to send, on a REST connector.
#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    pub method: HttpMethod,
    pub headers: BTreeMap<String, String>,
    /// GraphQL: `{query, variables}`.
    pub body: Option<Value>,
    /// Fields sent as `application/x-www-form-urlencoded` instead of `body` (D1285).
    pub form: Vec<(String, String)>,
    /// Path, query parameters, records and paging, as a pipeline step has them.
    pub read: RestQuery,
}

/// The name of a value worth exactly `"{{name}}"`.
fn token(v: &Value) -> Option<&str> {
    let inner = v.as_str()?.trim().strip_prefix("{{")?.strip_suffix("}}")?;
    (!inner.contains("{{") && !inner.contains("}}")).then(|| inner.trim())
}

/// Every string of a JSON template.
fn strings<'a>(v: &'a Value, out: &mut Vec<&'a Value>) {
    match v {
        Value::String(_) => out.push(v),
        Value::Array(a) => a.iter().for_each(|v| strings(v, out)),
        Value::Object(o) => o.values().for_each(|v| strings(v, out)),
        _ => {}
    }
}

fn filled_json(v: &Value, value: &dyn Fn(&str) -> Value) -> Value {
    match v {
        Value::String(_) => token(v).map_or_else(|| v.clone(), value),
        Value::Array(a) => a.iter().map(|v| filled_json(v, value)).collect(),
        Value::Object(o) => o
            .iter()
            .map(|(k, v)| (k.clone(), filled_json(v, value)))
            .collect(),
        _ => v.clone(),
    }
}

/// The values by name, without the cursor when a pipeline fills it.
fn named<'a>(
    params: &'a [(&'a NamedParam, Option<String>)],
    cursor: bool,
) -> Vec<crate::connectors::mongo::Given<'a>> {
    (params.iter())
        .filter(|(p, _)| !(cursor && p.name == "cursor"))
        .map(|(p, v)| (p.name.as_str(), p.kind, v.as_deref()))
        .collect()
}

fn typed(p: &NamedParam, v: &Option<String>) -> Value {
    match (p.kind, v) {
        (_, None) => Value::Null,
        (ParamKind::Integer, Some(t)) => t.parse::<i64>().map_or(Value::Null, Value::from),
        (ParamKind::Number, Some(t)) => t.parse::<f64>().map_or(Value::Null, Value::from),
        (ParamKind::Json, Some(t)) => serde_json::from_str(t).unwrap_or(Value::Null),
        (_, Some(t)) => Value::String(t.clone()),
    }
}

/// No segment a URL parser would fold away: the path stays under the base path.
fn path_ok(p: &str) -> bool {
    clean_path(p)
        && !p.split('/').any(|s| {
            matches!(
                s.to_ascii_lowercase().replace("%2e", ".").as_str(),
                "." | ".."
            )
        })
}

/// What the only operation of a GraphQL document does; `None` for a subscription, no
/// operation, or several.
fn operation(doc: &str) -> Option<QueryMode> {
    let mut found = Vec::new();
    let mut depth = 0i32;
    let mut at_start = true;
    let mut rest = doc;
    while let Some(c) = rest.chars().next() {
        let mut skip = c.len_utf8();
        if c == '#' {
            skip = rest.find(['\n', '\r']).unwrap_or(rest.len());
        } else if let Some(text) = rest.strip_prefix("\"\"\"") {
            skip = 6 + text.find("\"\"\"")?;
        } else if c == '"' {
            let mut escaped = false;
            let end = rest[1..].find(|c| {
                let end = c == '"' && !escaped;
                escaped = c == '\\' && !escaped;
                end
            })?;
            skip = end + 2;
        } else if matches!(c, '{' | '(' | '[') {
            if depth == 0 && at_start {
                found.push("query");
            }
            at_start = false;
            depth += 1;
        } else if matches!(c, '}' | ')' | ']') {
            depth -= 1;
            at_start = depth == 0 && c == '}';
        } else if c.is_ascii_alphabetic() {
            skip = rest
                .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                .unwrap_or(rest.len());
            if depth == 0 && at_start {
                at_start = false;
                if &rest[..skip] != "fragment" {
                    found.push(&rest[..skip]);
                }
            }
        }
        rest = &rest[skip..];
    }
    match (depth, found.as_slice()) {
        (0, ["query"]) => Some(QueryMode::Read),
        (0, ["mutation"]) => Some(QueryMode::Write),
        _ => None,
    }
}

impl NamedQuery {
    /// Every text that may hold a `{{param}}`, with its field.
    pub(super) fn templates(&self) -> Vec<(&'static str, &str)> {
        let mut out = vec![("sql", self.sql.as_str())];
        let mut json = Vec::new();
        if let Some(r) = &self.request {
            out.push(("request.path", &r.path));
            out.extend(r.query.values().map(|v| ("request.query", v.as_str())));
            out.extend(r.form.values().map(|v| ("request.form", v.as_str())));
            if let Some(b) = &r.body {
                strings(b, &mut json);
            }
            out.extend(
                json.drain(..)
                    .map(|v| ("request.body", v.as_str().unwrap_or(""))),
            );
        }
        if let Some(g) = &self.graphql {
            g.variables.values().for_each(|v| strings(v, &mut json));
            out.extend(
                json.drain(..)
                    .map(|v| ("graphql.variables", v.as_str().unwrap_or(""))),
            );
        }
        if let Some(m) = &self.mongodb {
            out.push(("mongodb.pipeline", &m.pipeline));
        }
        if let Some(s) = &self.elasticsearch {
            out.push(("elasticsearch.search", &s.search));
        }
        if let Some(p) = &self.paging {
            out.extend(
                p.page_size
                    .iter()
                    .filter_map(Value::as_str)
                    .map(|s| ("paging.page_size", s)),
            );
            out.extend(
                p.max_pages
                    .iter()
                    .filter_map(Value::as_str)
                    .map(|s| ("paging.max_pages", s)),
            );
        }
        out
    }

    pub(super) fn external_violations(&self, out: &mut Vec<String>) {
        let kind = self.kind;
        for (field, present, wanted) in [
            ("sql", !self.sql.trim().is_empty(), kind == QueryKind::Sql),
            ("request", self.request.is_some(), kind == QueryKind::Http),
            (
                "graphql",
                self.graphql.is_some(),
                kind == QueryKind::Graphql,
            ),
            (
                "mongodb",
                self.mongodb.is_some(),
                kind == QueryKind::Mongodb,
            ),
            (
                "elasticsearch",
                self.elasticsearch.is_some(),
                kind == QueryKind::Elasticsearch,
            ),
        ] {
            match (present, wanted) {
                (false, true) => out.push(format!("{field} required")),
                (true, false) => out.push(format!("{field} not_allowed")),
                _ => {}
            }
        }
        let json_len = |v: &Value| v.to_string().len();
        // Data statements only: a DDL commits by itself on some servers, and Tester
        // promises to undo what it wrote (D1166).
        let verb = self.sql.split_whitespace().next().unwrap_or("");
        if kind == QueryKind::Sql
            && self.mode == QueryMode::Write
            && !WRITE_VERBS.contains(&verb.to_ascii_lowercase().as_str())
        {
            out.push("sql write_statement".into());
        }
        if self.sql.len() > TEMPLATE_MAX {
            out.push(format!("sql max_length:{TEMPLATE_MAX}"));
        }
        if let Some(r) = &self.request {
            let reads = r.method == HttpMethod::Get;
            // A `POST` may be declared a read by its author: a search that changes nothing
            // (D1286). The import never declares it.
            let declared = r.method == HttpMethod::Post && self.mode == QueryMode::Read;
            if !declared && reads != (self.mode == QueryMode::Read) {
                out.push("mode mismatch".into());
            }
            // A value is encoded later: checked here with a plain one in its place.
            let path = substitute(&r.path, |_| Some("x".into())).unwrap_or_default();
            if !path.is_empty() && !path_ok(&path) {
                out.push("request.path invalid".into());
            }
            if !crate::connectors::fixed_headers_ok(&r.headers)
                || r.headers.values().any(|v| v.contains("{{"))
            {
                out.push("request.headers invalid".into());
            }
            if let Some(b) = &r.body {
                if reads {
                    out.push("request.body not_allowed".into());
                }
                if json_len(b) > TEMPLATE_MAX {
                    out.push(format!("request.body max_length:{TEMPLATE_MAX}"));
                }
            }
            let query = RestQuery {
                params: r.query.clone(),
                ..Default::default()
            };
            if query.check().is_some() {
                out.push("request.query invalid".into());
            }
            if !r.form.is_empty() {
                let fields = RestQuery {
                    params: r.form.clone(),
                    ..Default::default()
                };
                // A form is a write's body: a read pages in a JSON one (D1286).
                if reads || declared || r.body.is_some() {
                    out.push("request.form not_allowed".into());
                } else if fields.check().is_some() {
                    out.push("request.form invalid".into());
                }
            }
        }
        if let Some(g) = &self.graphql {
            if !g.path.is_empty() && (g.path.contains("{{") || !path_ok(&g.path)) {
                out.push("graphql.path invalid".into());
            }
            match operation(&g.query) {
                _ if !placeholders(&g.query).is_empty() => {
                    out.push("graphql.query token_in_string".into());
                }
                None => out.push("graphql.query invalid".into()),
                Some(m) if m != self.mode => out.push("mode mismatch".into()),
                _ => {}
            }
            let size: usize = g.variables.values().map(json_len).sum();
            if g.query.len() + size > TEMPLATE_MAX {
                out.push(format!("graphql max_length:{TEMPLATE_MAX}"));
            }
        }
        if let Some(m) = &self.mongodb {
            if self.mode == QueryMode::Write {
                out.push("mode mismatch".into());
            }
            if m.pipeline.len() > TEMPLATE_MAX {
                out.push(format!("mongodb.pipeline max_length:{TEMPLATE_MAX}"));
            } else if let Some((field, token)) = m.check() {
                out.push(format!("mongodb.{field} {token}"));
            }
        }
        if let Some(s) = &self.elasticsearch {
            if self.mode == QueryMode::Write {
                out.push("mode mismatch".into());
            }
            if s.search.len() > TEMPLATE_MAX {
                out.push(format!("elasticsearch.search max_length:{TEMPLATE_MAX}"));
            } else if let Some((field, token)) = s.check() {
                out.push(format!("elasticsearch.{field} {token}"));
            }
        }
        let mut json = Vec::new();
        if let Some(b) = self.request.as_ref().and_then(|r| r.body.as_ref()) {
            strings(b, &mut json);
        }
        for v in self.graphql.iter().flat_map(|g| g.variables.values()) {
            strings(v, &mut json);
        }
        if json
            .iter()
            .any(|v| token(v).is_none() && !placeholders(v.as_str().unwrap_or("")).is_empty())
        {
            out.push("params token_in_string".into());
        }
        let pages = matches!(kind, QueryKind::Http | QueryKind::Graphql);
        if !self.records.is_empty() && (!pages || !rest::pointer_ok(&self.records)) {
            out.push("records invalid".into());
        }
        if let Some(p) = &self.paging {
            if !pages || self.mode == QueryMode::Write {
                out.push("paging mismatch".into());
                return;
            }
            for (field, v) in [("page_size", &p.page_size), ("max_pages", &p.max_pages)] {
                let name = v.as_ref().and_then(token);
                let integer = |n: &str| {
                    self.params
                        .iter()
                        .any(|p| p.name == n && p.kind == ParamKind::Integer)
                };
                if name.is_some_and(|n| !integer(n)) {
                    out.push(format!("paging.{field} not_integer"));
                }
            }
            let ok = p
                .onto(RestQuery::default(), &|_| Some("1".into()))
                .is_ok_and(|q| q.check().is_none());
            let graphql_ok = kind != QueryKind::Graphql
                || (matches!(p.paging, Paging::None | Paging::Cursor) && p.size_param.is_empty());
            if !ok || !graphql_ok {
                out.push("paging invalid".into());
            }
        }
    }

    /// The SQL of a connector, its values left to the driver: `$1` for PostgreSQL,
    /// `?` for MySQL, `@P1` for SQL Server, `{p1:<type>}` for
    /// ClickHouse, a literal in hexadecimal for Trino. A value never becomes SQL (D1162).
    pub fn bound(&self, given: &Given, dialect: Dialect) -> Result<BoundSql, Refused> {
        // Its interface binds nothing: even its own drivers write the values in.
        if dialect == Dialect::Trino {
            return Ok(BoundSql {
                text: self.written(given, dialect, false)?,
                values: Vec::new(),
            });
        }
        let params = self.values(given)?;
        let mut used: Vec<usize> = Vec::new();
        let text = substitute(&self.sql, |name| {
            let i = params.iter().position(|(p, _)| p.name == name)?;
            if dialect == Dialect::Mysql {
                used.push(i);
                return Some("?".into());
            }
            let at = used.iter().position(|u| *u == i).unwrap_or_else(|| {
                used.push(i);
                used.len() - 1
            });
            let n = at + 1;
            Some(match dialect {
                Dialect::SqlServer => format!("@P{n}"),
                Dialect::Clickhouse => {
                    let ty = clickhouse_type(params[i].0.kind);
                    // `LIMIT` refuses a type that takes nulls.
                    match params[i].1 {
                        Some(_) => format!("{{p{n}:{ty}}}"),
                        None => format!("{{p{n}:Nullable({ty})}}"),
                    }
                }
                _ => format!("${n}"),
            })
        })?;
        Ok(BoundSql {
            text,
            values: used
                .into_iter()
                .map(|i| (params[i].0.kind, params[i].1.clone()))
                .collect(),
        })
    }

    /// The statement with its values written in, for a read whose server cannot bind
    /// them: a pipeline copies the rows out (D1170). `{{cursor}}` stays when `cursor`
    /// says the pipeline fills it.
    pub fn written(
        &self,
        given: &Given,
        dialect: Dialect,
        cursor: bool,
    ) -> Result<String, Refused> {
        let params = self.values(given)?;
        substitute(&self.sql, |name| {
            if cursor && name == "cursor" {
                return Some(crate::connectors::CURSOR_PLACEHOLDER.into());
            }
            let (p, v) = params.iter().find(|(p, _)| p.name == name)?;
            Some(match v {
                None => "NULL".into(),
                Some(v) => literal(p.kind, v, dialect),
            })
        })
    }

    /// The stages of a `mongodb` query with its values. `{{cursor}}` stays when `cursor`
    /// says the pipeline fills it.
    pub fn stages(&self, given: &Given, cursor: bool) -> Result<Vec<Node>, Refused> {
        let params = self.values(given)?;
        self.mongodb
            .as_ref()
            .ok_or_else(|| ("mongodb".to_string(), "required".to_string()))?
            .stages(&named(&params, cursor))
            .map_err(|name| (name, "invalid".into()))
    }

    /// The search of an `elasticsearch` query with its values, as [`Self::stages`].
    pub fn search(&self, given: &Given, cursor: bool) -> Result<Search, Refused> {
        let params = self.values(given)?;
        self.elasticsearch
            .as_ref()
            .ok_or_else(|| ("elasticsearch".to_string(), "required".to_string()))?
            .filled(&named(&params, cursor))
            .map_err(|name| (name, "invalid".into()))
    }

    /// The call of an `http` or `graphql` query. `default_paging` is the connector's,
    /// used by an `http` read that declares none (D1234).
    pub fn call(
        &self,
        given: &Given,
        default_paging: Option<&QueryPaging>,
    ) -> Result<Call, Refused> {
        let params = self.values(given)?;
        let find = |name: &str| params.iter().find(|(p, _)| p.name == name);
        let text = |name: &str| find(name).and_then(|(_, v)| v.clone());
        let json = |name: &str| find(name).map_or(Value::Null, |(p, v)| typed(p, v));
        let mut read = RestQuery {
            records: self.records.clone(),
            ..Default::default()
        };
        let mut paging = self.paging.as_ref();
        let mut form = Vec::new();
        let (method, headers, body) = match (&self.request, &self.graphql) {
            (Some(r), _) => {
                // An absent or empty value would make another path.
                for name in placeholders(&r.path) {
                    if text(name).is_none_or(|t| t.is_empty()) {
                        return Err((name.to_string(), "required".into()));
                    }
                }
                read.path = substitute(&r.path, |n| text(n).map(|t| crate::urlencode(&t)))?;
                if !read.path.is_empty() && !path_ok(&read.path) {
                    let name = placeholders(&r.path).first().map_or("path", |n| *n);
                    return Err((name.to_string(), "invalid".into()));
                }
                for (k, v) in &r.query {
                    // An optional parameter left out takes its URL parameter with it.
                    if placeholders(v).iter().any(|n| text(n).is_none()) {
                        continue;
                    }
                    let v = substitute(v, &text)?;
                    read.params.insert(k.clone(), v);
                }
                // The connector's paging is for `GET`: a declared read sets its own.
                if self.mode == QueryMode::Read && r.method == HttpMethod::Get {
                    paging = paging.or(default_paging);
                }
                let mut body = r.body.as_ref().map(|b| filled_json(b, &json));
                // A declared read always sends a body: its page fields go there.
                if r.method == HttpMethod::Post && self.mode == QueryMode::Read {
                    body = Some(
                        body.filter(|b| !b.is_null())
                            .unwrap_or_else(|| serde_json::json!({})),
                    );
                }
                // A declared read pages through fields of its body (D1286).
                let paged = paging.is_some() && r.method == HttpMethod::Post;
                if paged
                    && body
                        .as_ref()
                        .is_some_and(|b| !b.is_object() && !b.is_null())
                {
                    let name = r.body.as_ref().and_then(token).unwrap_or("body");
                    return Err((name.to_string(), "not_object".into()));
                }
                for (k, v) in &r.form {
                    if placeholders(v).iter().any(|n| text(n).is_none()) {
                        continue;
                    }
                    form.push((k.clone(), substitute(v, &text)?));
                }
                (r.method, r.headers.clone(), body)
            }
            (None, Some(g)) => {
                read.path = g.path.clone();
                let vars = filled_json(&Value::Object(g.variables.clone()), &json);
                let body = serde_json::json!({"query": g.query, "variables": vars});
                (HttpMethod::Post, BTreeMap::new(), Some(body))
            }
            (None, None) => return Err(("request".into(), "required".into())),
        };
        if let Some(p) = paging {
            read = p.onto(read, &text)?;
        }
        Ok(Call {
            method,
            headers,
            body,
            form,
            read,
        })
    }
}

/// The SQL of a database connector.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dialect {
    Postgres,
    Mysql,
    SqlServer,
    Clickhouse,
    Trino,
}

/// A read for ClickHouse, in a sub-query: a `FORMAT` of its own is refused there, as is
/// every statement but a `SELECT`.
pub fn clickhouse_read(sql: &str, after: &str) -> String {
    let sql = sql.trim_end().trim_end_matches(';');
    format!("SELECT * FROM ({sql}\n) q{after}")
}

fn clickhouse_type(kind: ParamKind) -> &'static str {
    match kind {
        ParamKind::Integer => "Int64",
        ParamKind::Number => "Float64",
        ParamKind::Date => "Date32",
        ParamKind::Timestamp => "DateTime64(6, 'UTC')",
        ParamKind::Uuid => "UUID",
        ParamKind::Text | ParamKind::Choice | ParamKind::Json | ParamKind::Table => "String",
    }
}

/// A checked value as SQL. The text leaves no character a server setting could read
/// another way: an escaped string on PostgreSQL, hexadecimal elsewhere.
pub fn literal(kind: ParamKind, v: &str, dialect: Dialect) -> String {
    use Dialect::{Clickhouse, Mysql, Postgres, SqlServer, Trino};
    // Sent without its zone: UTC, as a bound value is.
    let utc = match (kind, dialect) {
        (ParamKind::Timestamp, Mysql | Clickhouse | Trino) => {
            v.parse::<chrono::DateTime<chrono::Utc>>().ok()
        }
        _ => None,
    };
    let utc = utc.map(|t| t.format("%F %T%.6f").to_string());
    let v = utc.as_deref().unwrap_or(v);
    let text = match dialect {
        Postgres => format!("E'{}'", v.replace('\\', "\\\\").replace('\'', "''")),
        Mysql => {
            let hex: String = v.bytes().map(|b| format!("{b:02x}")).collect();
            format!("CONVERT(x'{hex}' USING utf8mb4)")
        }
        SqlServer => {
            let hex: String = v
                .encode_utf16()
                .map(|u| format!("{:04x}", u.swap_bytes()))
                .collect();
            format!("CAST(0x{hex} AS nvarchar(max))")
        }
        Clickhouse => {
            let hex: String = v.bytes().map(|b| format!("\\x{b:02x}")).collect();
            format!("'{hex}'")
        }
        Trino => {
            let hex: String = v.bytes().map(|b| format!("{b:02x}")).collect();
            format!("from_utf8(X'{hex}')")
        }
    };
    match (kind, dialect) {
        // `LIMIT` refuses a parenthesis there.
        (ParamKind::Integer, Trino) if !v.starts_with('-') => v.to_string(),
        // Checked as numbers.
        (ParamKind::Integer | ParamKind::Number, _) => format!("({v})"),
        (ParamKind::Date | ParamKind::Timestamp | ParamKind::Uuid, Clickhouse) => {
            format!("CAST({text} AS {})", clickhouse_type(kind))
        }
        (ParamKind::Date, _) => format!("CAST({text} AS date)"),
        (ParamKind::Timestamp, Postgres) => format!("CAST({text} AS timestamptz)"),
        (ParamKind::Timestamp, SqlServer) => format!("CAST({text} AS datetimeoffset)"),
        (ParamKind::Timestamp, Trino) => {
            format!("CAST({text} AS timestamp(6) with time zone)")
        }
        (ParamKind::Uuid, Postgres | Trino) => format!("CAST({text} AS uuid)"),
        (ParamKind::Uuid, SqlServer) => format!("CAST({text} AS uniqueidentifier)"),
        _ => text,
    }
}

#[cfg(test)]
mod tests;
