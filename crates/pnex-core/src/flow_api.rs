//! A flow called as an API (business-automation.md §3.4–3.6, D1416–D1426): the node
//! `api_in` takes the call, `api_out` gives the answer. serde-only, wasm32-safe.
//!
//! The runtime is untrusted: the route, the mapping and the callers come from the deployed
//! config, and the backend keeps the run.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::ontology::flow::FlowNodeRef;

/// Prefix of every exposed route.
pub const ROUTE_PREFIX: &str = "/api/v1/x/";
/// Calling an exposed flow and reading its runs.
pub const CALL: &str = "flows:call";
/// Deploying a flow that holds an `api_in` node.
pub const EXPOSE: &str = "flows:expose";
pub const SYNC_TIMEOUT_DEFAULT_S: u32 = 30;
pub const SYNC_TIMEOUT_MAX_S: u32 = 120;
const SEGMENTS_MAX: usize = 8;
const FIELDS_MAX: usize = 32;
/// Headers a mapping cannot read, and the backend never hands to a flow.
pub const SECRET_HEADERS: &[&str] = &["authorization", "cookie", "proxy-authorization"];
/// Where PNeX tells the caller that its run waits for a person or is over.
pub const CALLBACK_HEADER: &str = "callback-url";
/// The callback is signed like the webhooks of pnex-notify: these headers, HMAC-SHA256 of
/// `timestamp.body` under the key of the exposed flow.
pub const CALLBACK_TIMESTAMP_HEADER: &str = "x-pnex-timestamp";
pub const CALLBACK_SIGNATURE_HEADER: &str = "x-pnex-signature";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ApiMethod {
    #[default]
    Post,
    Get,
}

impl ApiMethod {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
        }
    }
}

/// D1423: `sync` answers the output or 504, `async` answers 202 at once, `auto` waits
/// `sync_timeout_s` then answers what it has.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CallMode {
    #[default]
    Auto,
    Sync,
    Async,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiInConfig {
    /// After [`ROUTE_PREFIX`]: literal segments and `{param}` segments.
    #[serde(default)]
    pub route: String,
    #[serde(default)]
    pub method: ApiMethod,
    #[serde(default)]
    pub mode: CallMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sync_timeout_s: Option<u32>,
    /// Message field → rule, such as `path.id` or `query.since | default("30d")`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub map: BTreeMap<String, String>,
    /// `role:<key>`: a managed or custom role. Empty = anyone who may call flows.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub callers: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiOutConfig {
    /// Answer field → path in the message, such as `payload.rows`. Empty = `msg.payload`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub body: BTreeMap<String, String>,
}

/// Where a value of the call comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Path,
    Query,
    Body,
    Header,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Int,
    Number,
    Bool,
    Date,
    Uuid,
    Email,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Filter {
    Default(Value),
    Max(f64),
    Min(f64),
    Enum(Vec<String>),
    Format(Format),
}

/// One rule of the mapping: a source, a name, then filters (D1418).
#[derive(Debug, Clone, PartialEq)]
pub struct Rule {
    pub source: Source,
    pub name: String,
    pub filters: Vec<Filter>,
}

/// The parts of one call.
#[derive(Debug, Default)]
pub struct Call {
    pub path: BTreeMap<String, String>,
    pub query: BTreeMap<String, String>,
    pub body: Value,
    /// Lower-case names.
    pub headers: BTreeMap<String, String>,
}

/// The event that hands a call to its `api_in` node.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ApiCallEvent {
    pub run_id: String,
    pub flow_id: i64,
    pub node_id: String,
    pub input: Map<String, Value>,
    /// Set when the call comes back after a person decided the proposal the run waited
    /// for: `proposal_id`, `status` (always `accepted`) and `reason`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision: Option<Value>,
}

/// `api_out` gives the answer of the run named by `node.run_id`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FlowApiOut {
    pub node: FlowNodeRef,
    pub body: Value,
}

/// State of a run (§3.6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    Queued,
    Running,
    WaitingHuman,
    Succeeded,
    Failed,
    Cancelled,
}

impl RunStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::WaitingHuman => "waiting_human",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        [
            Self::Queued,
            Self::Running,
            Self::WaitingHuman,
            Self::Succeeded,
            Self::Failed,
            Self::Cancelled,
        ]
        .into_iter()
        .find(|v| v.as_str() == s)
    }

    pub fn is_over(self) -> bool {
        matches!(self, Self::Succeeded | Self::Failed | Self::Cancelled)
    }
}

/// An exposed flow holds only these kinds: each one acts with the caller's rights or
/// touches no data, so no node falls back on the rights of who deployed (D1422).
pub fn may_be_exposed(kind: &crate::flow::FlowNodeKind) -> bool {
    use crate::flow::FlowNodeKind as K;
    matches!(
        kind,
        K::ApiIn { .. }
            | K::ApiOut { .. }
            | K::Calc { .. }
            | K::JsonSplit { .. }
            | K::JsonMerge { .. }
            | K::PnexFunction { .. }
            | K::Debug { .. }
            | K::OntologyQuery { .. }
            | K::OntologyAggregate { .. }
            | K::ObjectUpsert { .. }
            | K::LinkUpsert { .. }
            | K::NamedRequest { .. }
    )
}

/// The serde tag of a kind (`"object_upsert"`).
pub fn kind_name(kind: &crate::flow::FlowNodeKind) -> String {
    serde_json::to_value(kind)
        .ok()
        .and_then(|v| v["kind"].as_str().map(str::to_string))
        .unwrap_or_default()
}

fn is_ident(s: &str) -> bool {
    let mut c = s.chars();
    c.next().is_some_and(|f| f.is_ascii_lowercase() || f == '_')
        && c.all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_')
}

fn is_literal(s: &str) -> bool {
    let mut c = s.chars();
    c.next()
        .is_some_and(|f| f.is_ascii_lowercase() || f.is_ascii_digit())
        && c.all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_' || ch == '-')
}

fn param_of(segment: &str) -> Option<&str> {
    segment.strip_prefix('{')?.strip_suffix('}')
}

/// The `{param}` names of a route, in order.
pub fn route_params(route: &str) -> Vec<&str> {
    route.split('/').filter_map(param_of).collect()
}

pub fn route_is_valid(route: &str) -> bool {
    let segments: Vec<&str> = route.split('/').collect();
    let params = route_params(route);
    let unique = params
        .iter()
        .enumerate()
        .all(|(i, p)| !params[..i].contains(p));
    !route.is_empty()
        && segments.len() <= SEGMENTS_MAX
        && unique
        && segments
            .iter()
            .all(|s| param_of(s).map_or(is_literal(s), is_ident))
}

/// Two routes of one method that take the same calls.
pub fn route_shape(route: &str) -> String {
    route
        .split('/')
        .map(|s| if param_of(s).is_some() { "{}" } else { s })
        .collect::<Vec<_>>()
        .join("/")
}

/// The values of the `{param}` segments, when `path` takes this route.
pub fn match_route(route: &str, path: &str) -> Option<BTreeMap<String, String>> {
    let (want, got): (Vec<&str>, Vec<&str>) =
        (route.split('/').collect(), path.split('/').collect());
    if want.len() != got.len() {
        return None;
    }
    let mut values = BTreeMap::new();
    for (w, g) in want.iter().zip(&got) {
        match param_of(w) {
            Some(_) if g.is_empty() => return None,
            Some(name) => {
                values.insert(name.to_string(), g.to_string());
            }
            None if w != g => return None,
            None => {}
        }
    }
    Some(values)
}

/// Splits on `|` outside double quotes.
fn split_pipes(s: &str) -> Vec<&str> {
    let (mut parts, mut start, mut quoted) = (Vec::new(), 0, false);
    for (i, ch) in s.char_indices() {
        match ch {
            '"' => quoted = !quoted,
            '|' if !quoted => {
                parts.push(s[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(s[start..].trim());
    parts
}

fn parse_filter(f: &str) -> Result<Filter, String> {
    let bad = || format!("unknown filter `{f}`");
    let (name, args) = f.split_once('(').ok_or_else(bad)?;
    let args = args.strip_suffix(')').ok_or_else(bad)?.trim();
    let list: Vec<Value> = serde_json::from_str(&format!("[{args}]"))
        .map_err(|_| format!("bad arguments in `{f}`"))?;
    let number = || {
        list.first()
            .and_then(Value::as_f64)
            .filter(|_| list.len() == 1)
            .ok_or_else(|| format!("`{f}` takes one number"))
    };
    Ok(match name.trim() {
        "default" if list.len() == 1 => Filter::Default(list[0].clone()),
        "max" => Filter::Max(number()?),
        "min" => Filter::Min(number()?),
        "enum" if !list.is_empty() => Filter::Enum(
            list.iter()
                .map(|v| v.as_str().map(str::to_string))
                .collect::<Option<_>>()
                .ok_or_else(|| format!("`{f}` takes texts"))?,
        ),
        "format" => Filter::Format(match list.first().and_then(Value::as_str) {
            Some("int") => Format::Int,
            Some("number") => Format::Number,
            Some("bool") => Format::Bool,
            Some("date") => Format::Date,
            Some("uuid") => Format::Uuid,
            Some("email") => Format::Email,
            _ => return Err(format!("`{f}`: int, number, bool, date, uuid or email")),
        }),
        _ => return Err(bad()),
    })
}

pub fn parse_rule(rule: &str) -> Result<Rule, String> {
    let parts = split_pipes(rule);
    let (source, name) = parts[0]
        .split_once('.')
        .ok_or_else(|| format!("`{}` names no source", parts[0]))?;
    let source = match source {
        "path" => Source::Path,
        "query" => Source::Query,
        "body" => Source::Body,
        "header" => Source::Header,
        _ => return Err(format!("source `{source}`: path, query, body or header")),
    };
    let name_ok = match source {
        Source::Body => name.split('.').all(|p| !p.is_empty()),
        // The caller's credentials never reach a flow.
        Source::Header => is_literal(name) && !SECRET_HEADERS.contains(&name),
        _ => !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'),
    };
    if !name_ok {
        return Err(format!("bad name `{name}`"));
    }
    let filters = parts[1..]
        .iter()
        .map(|f| parse_filter(f))
        .collect::<Result<_, _>>()?;
    Ok(Rule {
        source,
        name: name.to_string(),
        filters,
    })
}

fn to_number(v: &Value, int: bool) -> Option<Value> {
    let n = match v {
        Value::Number(n) => n.as_f64()?,
        Value::String(s) => s.trim().parse::<f64>().ok()?,
        _ => return None,
    };
    if !n.is_finite() || int && n.fract() != 0.0 {
        return None;
    }
    // Integers stay integers in the message.
    match n.fract() == 0.0 && n.abs() < 9.0e15 {
        true => Some(Value::from(n as i64)),
        false => serde_json::Number::from_f64(n).map(Value::Number),
    }
}

fn formatted(v: Value, format: Format) -> Option<Value> {
    let text = v.as_str();
    match format {
        Format::Int => to_number(&v, true),
        Format::Number => to_number(&v, false),
        Format::Bool => match (&v, text) {
            (Value::Bool(_), _) => Some(v),
            (_, Some("true")) => Some(Value::Bool(true)),
            (_, Some("false")) => Some(Value::Bool(false)),
            _ => None,
        },
        Format::Date => text
            .filter(|t| chrono::NaiveDate::parse_from_str(t, "%Y-%m-%d").is_ok())
            .map(|_| v.clone()),
        Format::Uuid => text
            .filter(|t| uuid::Uuid::parse_str(t).is_ok())
            .map(|_| v.clone()),
        Format::Email => text
            .filter(|t| {
                t.split_once('@')
                    .is_some_and(|(a, d)| !a.is_empty() && d.contains('.') && !t.contains(' '))
            })
            .map(|_| v.clone()),
    }
}

fn number_token(n: f64) -> String {
    if n.fract() == 0.0 {
        format!("{}", n as i64)
    } else {
        n.to_string()
    }
}

/// One value of the call through its rule; `Err` is a field token (`required`,
/// `format:int`, `max:500`, `min:1`, `enum`).
fn value_of(rule: &Rule, call: &Call) -> Result<Option<Value>, String> {
    let raw = match rule.source {
        Source::Path => call.path.get(&rule.name).cloned().map(Value::String),
        Source::Query => call.query.get(&rule.name).cloned().map(Value::String),
        Source::Header => call.headers.get(&rule.name).cloned().map(Value::String),
        Source::Body => rule
            .name
            .split('.')
            .try_fold(&call.body, |v, k| v.get(k))
            .filter(|v| !v.is_null())
            .cloned(),
    };
    let Some(mut v) = raw else {
        return rule
            .filters
            .iter()
            .find_map(|f| match f {
                Filter::Default(d) => Some(Some(d.clone())),
                _ => None,
            })
            .ok_or_else(|| "required".to_string());
    };
    let bounded = rule
        .filters
        .iter()
        .any(|f| matches!(f, Filter::Max(_) | Filter::Min(_)));
    let format = rule.filters.iter().find_map(|f| match f {
        Filter::Format(x) => Some(*x),
        _ => None,
    });
    if let Some(format) = format.or(bounded.then_some(Format::Number)) {
        let token = match format {
            Format::Int => "int",
            Format::Number => "number",
            Format::Bool => "bool",
            Format::Date => "date",
            Format::Uuid => "uuid",
            Format::Email => "email",
        };
        v = formatted(v, format).ok_or_else(|| format!("format:{token}"))?;
    }
    for f in &rule.filters {
        match f {
            Filter::Max(m) if v.as_f64().is_some_and(|n| n > *m) => {
                return Err(format!("max:{}", number_token(*m)))
            }
            Filter::Min(m) if v.as_f64().is_some_and(|n| n < *m) => {
                return Err(format!("min:{}", number_token(*m)))
            }
            Filter::Enum(list) if !v.as_str().is_some_and(|s| list.iter().any(|e| e == s)) => {
                return Err("enum".into())
            }
            _ => {}
        }
    }
    Ok(Some(v))
}

/// The message of one call, or the refused fields with their token (requirement 3).
pub fn apply(
    map: &BTreeMap<String, String>,
    call: &Call,
) -> Result<Map<String, Value>, BTreeMap<String, String>> {
    let (mut input, mut refused) = (Map::new(), BTreeMap::new());
    for (field, text) in map {
        // A deployed mapping was checked: a rule that no longer reads gives nothing.
        let Ok(rule) = parse_rule(text) else {
            continue;
        };
        match value_of(&rule, call) {
            Ok(Some(v)) => {
                input.insert(field.clone(), v);
            }
            Ok(None) => {}
            Err(token) => {
                let name = match rule.source {
                    Source::Path => "path",
                    Source::Query => "query",
                    Source::Body => "body",
                    Source::Header => "header",
                };
                refused.insert(format!("{name}.{}", rule.name), token);
            }
        }
    }
    match refused.is_empty() {
        true => Ok(input),
        false => Err(refused),
    }
}

impl ApiInConfig {
    pub fn sync_timeout(&self) -> u32 {
        self.sync_timeout_s.unwrap_or(SYNC_TIMEOUT_DEFAULT_S)
    }

    /// Save validation, without the database: route conflicts are checked at deploy.
    pub fn check(&self) -> Option<(&'static str, String)> {
        if !route_is_valid(&self.route) {
            return Some((
                "flow_api_route_invalid",
                "give a route of lower-case segments and {param} segments, 8 at most".into(),
            ));
        }
        if !(1..=SYNC_TIMEOUT_MAX_S).contains(&self.sync_timeout()) {
            return Some((
                "flow_api_timeout_invalid",
                format!("the wait is 1 to {SYNC_TIMEOUT_MAX_S} seconds"),
            ));
        }
        let params = route_params(&self.route);
        if self.map.len() > FIELDS_MAX {
            return Some((
                "flow_api_map_invalid",
                format!("{FIELDS_MAX} fields at most"),
            ));
        }
        for (field, text) in &self.map {
            let rule = match parse_rule(text) {
                Ok(r) if is_ident(field) => r,
                Ok(_) => return Some(("flow_api_map_invalid", format!("bad field `{field}`"))),
                Err(e) => return Some(("flow_api_map_invalid", format!("{field}: {e}"))),
            };
            let wrong = match rule.source {
                Source::Path => !params.contains(&rule.name.as_str()),
                Source::Body => self.method == ApiMethod::Get,
                _ => false,
            };
            if wrong {
                return Some((
                    "flow_api_map_invalid",
                    format!("{field}: the route takes no `{text}`"),
                ));
            }
        }
        let callers_ok = self.callers.iter().all(|c| {
            c.strip_prefix("role:")
                .is_some_and(|r| !r.is_empty() && r.len() <= 64)
        });
        if !callers_ok {
            return Some((
                "flow_api_callers_invalid",
                "name each caller as role:<key>".into(),
            ));
        }
        None
    }
}

impl ApiOutConfig {
    pub fn check(&self) -> Option<(&'static str, String)> {
        let ok = self.body.len() <= FIELDS_MAX
            && self
                .body
                .iter()
                .all(|(k, p)| is_ident(k) && !p.trim().is_empty());
        (!ok).then(|| {
            (
                "flow_api_body_invalid",
                format!("{FIELDS_MAX} answer fields at most, each with a path in the message"),
            )
        })
    }

    /// The answer from the message.
    pub fn answer(&self, msg: &Value) -> Value {
        let at = |p: &str| {
            p.trim()
                .trim_start_matches("msg.")
                .split('.')
                .try_fold(msg, |v, k| v.get(k))
                .cloned()
                .unwrap_or(Value::Null)
        };
        match self.body.is_empty() {
            true => at("payload"),
            false => Value::Object(self.body.iter().map(|(k, p)| (k.clone(), at(p))).collect()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn call(path: &[(&str, &str)], query: &[(&str, &str)], body: Value) -> Call {
        let m = |p: &[(&str, &str)]| {
            p.iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect()
        };
        Call {
            path: m(path),
            query: m(query),
            body,
            headers: BTreeMap::new(),
        }
    }

    fn map(rules: &[(&str, &str)]) -> BTreeMap<String, String> {
        rules
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn a_route_takes_its_params() {
        assert!(route_is_valid("orders/{customer_id}"));
        assert!(!route_is_valid("orders/{id}/{id}"));
        assert!(!route_is_valid("Orders"));
        assert!(!route_is_valid("orders//x"));
        let got = match_route("orders/{customer_id}", "orders/c-12").unwrap();
        assert_eq!(got["customer_id"], "c-12");
        assert!(match_route("orders/{id}", "orders").is_none());
        assert!(match_route("orders/{id}", "orders/").is_none());
        assert_eq!(route_shape("a/{x}/b"), route_shape("a/{y}/b"));
    }

    #[test]
    fn the_mapping_reads_converts_and_refuses() {
        let m = map(&[
            ("customer_id", "path.customer_id"),
            ("since", r#"query.since | default("30d")"#),
            ("limit", "query.limit | max(500)"),
            ("kind", r#"body.kind | enum("a", "b|c")"#),
        ]);
        let ok = apply(
            &m,
            &call(
                &[("customer_id", "c1")],
                &[("limit", "20")],
                json!({"kind": "b|c"}),
            ),
        )
        .unwrap();
        assert_eq!(
            Value::Object(ok),
            json!({"customer_id": "c1", "since": "30d", "limit": 20, "kind": "b|c"})
        );
        let refused = apply(&m, &call(&[], &[("limit", "900")], json!({"kind": "z"}))).unwrap_err();
        assert_eq!(refused["path.customer_id"], "required");
        assert_eq!(refused["query.limit"], "max:500");
        assert_eq!(refused["body.kind"], "enum");
        let bad = apply(
            &m,
            &call(
                &[("customer_id", "c")],
                &[("limit", "x")],
                json!({"kind": "a"}),
            ),
        );
        assert_eq!(bad.unwrap_err()["query.limit"], "format:number");
    }

    #[test]
    fn formats_check_the_value() {
        let m = map(&[
            ("id", r#"query.id | format("uuid")"#),
            ("n", r#"query.n | format("int") | min(1)"#),
            ("d", r#"query.d | format("date")"#),
        ]);
        let refused = apply(
            &m,
            &call(
                &[],
                &[("id", "nope"), ("n", "0"), ("d", "2026-13-01")],
                Value::Null,
            ),
        )
        .unwrap_err();
        assert_eq!(refused["query.id"], "format:uuid");
        assert_eq!(refused["query.n"], "min:1");
        assert_eq!(refused["query.d"], "format:date");
    }

    #[test]
    fn a_config_is_checked_before_deploy() {
        let mut c = ApiInConfig {
            route: "orders/{customer_id}".into(),
            map: map(&[("c", "path.customer_id")]),
            ..Default::default()
        };
        assert_eq!(c.check(), None);
        c.map = map(&[("c", "path.other")]);
        assert_eq!(c.check().unwrap().0, "flow_api_map_invalid");
        c.map = map(&[("c", "body.x")]);
        c.method = ApiMethod::Get;
        assert_eq!(c.check().unwrap().0, "flow_api_map_invalid");
        c.map = map(&[("c", "query.x | clamp(3)")]);
        assert_eq!(c.check().unwrap().0, "flow_api_map_invalid");
        c.map.clear();
        c.callers = vec!["portal".into()];
        assert_eq!(c.check().unwrap().0, "flow_api_callers_invalid");
        c.callers = vec!["role:portal".into()];
        c.map = map(&[("t", "header.authorization")]);
        assert_eq!(c.check().unwrap().0, "flow_api_map_invalid");
        c.map.clear();
        c.sync_timeout_s = Some(600);
        assert_eq!(c.check().unwrap().0, "flow_api_timeout_invalid");
    }

    #[test]
    fn the_answer_comes_from_the_message() {
        let msg = json!({"payload": {"rows": [1, 2]}, "run_id": "r"});
        assert_eq!(
            ApiOutConfig::default().answer(&msg),
            json!({"rows": [1, 2]})
        );
        let out = ApiOutConfig {
            body: map(&[("orders", "payload.rows"), ("gone", "msg.nope")]),
        };
        assert_eq!(out.answer(&msg), json!({"orders": [1, 2], "gone": null}));
    }
}
