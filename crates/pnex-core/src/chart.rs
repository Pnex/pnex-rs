//! Charts as code (viz.md §3.7, D1179–D1185): a YAML document that says which
//! rows to read and how one renderer draws them. It never carries rows (D1181),
//! a URL, an image nor HTML (D1183). Its text is the only source: the server
//! keeps it as written and translates nothing.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::aggregate::AggregateWidgetOptions;
use crate::err_codes;
use crate::manifest::Manifest;
use crate::named_query::{name_ok, NamedQuery, QueryMode};
use crate::viz::SourceRef;

pub const KIND: &str = "Chart";
pub const DOCUMENT_MAX_BYTES: usize = 128 * 1024;
pub const NAME_MAX: usize = 255;
/// Shortest delay between two reads of a query (D1182).
pub const REFRESH_MIN_S: u32 = 60;

/// ECharts types that do not read the `dataset`: their series names columns in
/// `rows` (D1185).
const LINK_TYPES: [&str; 2] = ["sankey", "graph"];
const PATH_TYPES: [&str; 3] = ["tree", "treemap", "sunburst"];

pub type ChartDoc = Manifest<ChartSpec>;

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChartSpec {
    /// The name shown.
    pub name: String,
    #[serde(default)]
    pub names: BTreeMap<String, String>,
    #[serde(default)]
    pub description: String,
    pub data: ChartData,
    /// Column of the clicked mark to the dashboard filter it sets (D1186).
    #[serde(default)]
    pub emits: BTreeMap<String, String>,
    /// A raw Apache ECharts option.
    #[serde(default)]
    pub echarts: Option<Map<String, Value>>,
    #[serde(default)]
    pub perspective: Option<PerspectiveView>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChartData {
    #[serde(default)]
    pub query: Option<ChartQuery>,
    /// A live source instead of a query.
    #[serde(default)]
    pub source: Option<SourceRef>,
    /// The series of `source` in one value per time range or per slice of the day (D182),
    /// instead of its points.
    #[serde(default)]
    pub aggregate: Option<AggregateWidgetOptions>,
    /// Values of the query's parameters; `$name` reads a dashboard filter.
    #[serde(default)]
    pub params: Map<String, Value>,
    #[serde(default)]
    pub refresh_s: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(try_from = "Value")]
pub enum ChartQuery {
    /// `<pack>/<key>`, or the id of a query of the org.
    Named(String),
    /// Written in the chart, in the D948 form without key nor name.
    Inline(Box<NamedQuery>),
}

impl TryFrom<Value> for ChartQuery {
    type Error = String;

    fn try_from(v: Value) -> Result<Self, String> {
        match v {
            Value::String(id) => Ok(Self::Named(id)),
            Value::Object(mut q) => {
                // The chart has the name; a name here would say nothing.
                for field in ["key", "name", "names", "collection", "folder"] {
                    if q.contains_key(field) {
                        return Err(format!("query.{field} is not allowed"));
                    }
                }
                q.insert("name".into(), "chart".into());
                serde_json::from_value(Value::Object(q))
                    .map(|q| Self::Inline(Box::new(q)))
                    .map_err(|e| e.to_string())
            }
            _ => Err("query is a name or a query".into()),
        }
    }
}

/// The configuration of a Perspective view (D1180).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PerspectiveView {
    #[serde(default)]
    pub plugin: Option<String>,
    #[serde(default)]
    pub group_by: Vec<String>,
    #[serde(default)]
    pub split_by: Vec<String>,
    #[serde(default)]
    pub columns: Vec<String>,
    #[serde(default)]
    pub aggregates: Map<String, Value>,
    #[serde(default)]
    pub filter: Vec<Value>,
    #[serde(default)]
    pub sort: Vec<Value>,
}

/// One read of the rows of a chart.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ChartRead {
    /// Value of each dashboard filter (D1186). A parameter bound to an absent one takes
    /// the default of the query.
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(value_type = Object))]
    pub filters: Map<String, Value>,
}

impl ChartData {
    /// The dashboard filters its parameters read.
    pub fn filters(&self) -> impl Iterator<Item = &str> {
        let given = self.params.values().filter_map(Value::as_str);
        given.filter_map(|v| v.strip_prefix('$'))
    }

    /// The values of the query's parameters, `$name` read from `filters`.
    pub fn params_with(&self, filters: &Map<String, Value>) -> Map<String, Value> {
        let value = |v: &Value| match v.as_str().and_then(|s| s.strip_prefix('$')) {
            Some(name) => filters.get(name).cloned(),
            None => Some(v.clone()),
        };
        self.params
            .iter()
            .filter_map(|(k, v)| Some((k.clone(), value(v)?)))
            .collect()
    }
}

impl ChartSpec {
    /// The dashboard filters it names (D1186): those its parameters read and those a
    /// click sets.
    pub fn filters(&self) -> std::collections::BTreeSet<&str> {
        self.data
            .filters()
            .chain(self.emits.values().map(String::as_str))
            .collect()
    }
}

/// A problem of a document: where, and a machine token.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ChartViolation {
    pub path: String,
    pub token: String,
}

impl ChartViolation {
    pub fn new(path: impl Into<String>, token: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            token: token.into(),
        }
    }
}

/// Reads a document and checks all that needs no database.
pub fn parse(yaml: &str) -> Result<ChartDoc, Vec<ChartViolation>> {
    if yaml.len() > DOCUMENT_MAX_BYTES {
        let token = format!("max_bytes:{DOCUMENT_MAX_BYTES}");
        return Err(vec![ChartViolation::new("document", token)]);
    }
    // YAML 1.2 booleans only: `encode: { y: y }` names a column, not `true`.
    let options = serde_saphyr::options! { strict_booleans: true };
    let doc: ChartDoc = serde_saphyr::from_str_with_options(yaml, options)
        .map_err(|_| vec![ChartViolation::new("document", "yaml")])?;
    let v = doc.violations();
    if v.is_empty() {
        Ok(doc)
    } else {
        Err(v)
    }
}

impl ChartDoc {
    fn violations(&self) -> Vec<ChartViolation> {
        let mut out = Vec::new();
        let mut push = |path: &str, token: &str| out.push(ChartViolation::new(path, token));
        for (path, token) in self.envelope_violations(KIND) {
            push(path, &token);
        }
        let spec = &self.spec;
        if spec.name.trim().is_empty() || spec.name.chars().count() > NAME_MAX {
            push("spec.name", "invalid");
        }
        for filter in spec.emits.values() {
            if !name_ok(filter) {
                push("spec.emits", "invalid");
            }
        }
        if let Some(a) = &spec.data.aggregate {
            let source = spec.data.source.as_ref();
            if !source.is_some_and(|s| s.objects.is_none() && s.memory.is_none()) {
                push("spec.data.aggregate", "not_allowed");
            } else if let Some((code, _)) = a.check() {
                push("spec.data.aggregate", code);
            }
        }
        match (&spec.data.query, &spec.data.source) {
            (Some(q), None) => {
                if spec.data.refresh_s.is_some_and(|s| s < REFRESH_MIN_S) {
                    push("spec.data.refresh_s", &format!("min:{REFRESH_MIN_S}"));
                }
                if let ChartQuery::Inline(q) = q {
                    if q.mode != QueryMode::Read {
                        push("spec.data.query.mode", "read_only");
                    }
                    for v in q.saved_violations() {
                        let (field, token) = v.split_once(' ').unwrap_or((&v, "invalid"));
                        push(&format!("spec.data.query.{field}"), token);
                    }
                    for v in param_violations(q, &spec.data.params) {
                        push(&v.path, &v.token);
                    }
                }
            }
            (None, Some(s)) => {
                // Its own timer, and nothing to fill in.
                if spec.data.refresh_s.is_some() {
                    push("spec.data.refresh_s", "not_allowed");
                }
                if !spec.data.params.is_empty() {
                    push("spec.data.params", "not_allowed");
                }
                crate::viz::check_sources("chart", std::slice::from_ref(s), &mut |code, _| {
                    push("spec.data.source", code)
                });
            }
            _ => push("spec.data", "one_of:query,source"),
        }
        if spec.echarts.is_some() == spec.perspective.is_some() {
            push("spec", "one_of:echarts,perspective");
        }
        if let Some(option) = &spec.echarts {
            check_option(&mut out, "spec.echarts", option);
        }
        out
    }
}

/// What is wrong with the values `data.params` gives to `query`. A `$name` is
/// known only when a dashboard shows the chart: only its parameter is checked.
pub fn param_violations(query: &NamedQuery, given: &Map<String, Value>) -> Vec<ChartViolation> {
    let bound = |name: &str| {
        given
            .get(name)
            .and_then(Value::as_str)
            .is_some_and(|v| v.starts_with('$'))
    };
    let mut out: Vec<_> = given
        .iter()
        .filter(|(k, v)| {
            v.as_str()
                .and_then(|v| v.strip_prefix('$'))
                .is_some_and(|f| !name_ok(f))
                || bound(k) && !query.params.iter().any(|p| &p.name == *k)
        })
        .map(|(k, _)| ChartViolation::new(format!("spec.data.params.{k}"), "invalid"))
        .collect();
    let literal = NamedQuery {
        params: query
            .params
            .iter()
            .filter(|p| !bound(&p.name))
            .cloned()
            .collect(),
        ..query.clone()
    };
    let values: Map<String, Value> = given
        .iter()
        .filter(|(k, _)| !bound(k))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    if let Err((name, token)) = literal.values(&values) {
        out.push(ChartViolation::new(
            format!("spec.data.params.{name}"),
            token,
        ));
    }
    out
}

/// What a new chart reads, for the person to go on from.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Starter<'a> {
    /// A query with sample rows.
    Query,
    /// One series of a device over time.
    Series { device: &'a str, metric: &'a str },
    /// The objects of a type, counted by the values of a property.
    Objects {
        type_key: &'a str,
        property: &'a str,
    },
}

/// The document of a new chart.
pub fn starter(name: &str, what: Starter) -> String {
    // A JSON string is a YAML string too.
    let text = |s: &str| Value::from(s).to_string();
    let key = crate::manifest::key_from(name, "chart");
    let (data, axes) = match what {
        Starter::Series { device, metric } => (
            format!(
                "source: {{ metric: {}, device_id: {}, window: 24h }}",
                text(metric),
                text(device)
            ),
            "xAxis: { type: time }
    yAxis: { type: value, scale: true }
    series:
      - { type: line, showSymbol: false, encode: { x: time, y: value } }"
                .to_string(),
        ),
        Starter::Objects { type_key, property } => (
            format!(
                "source:
      metric: \"\"
      device_id: \"\"
      window: 1h
      objects:
        query: {{ type_key: {type_key} }}
        group_by: [{{ property: {property} }}]
        metrics: [{{ key: n, op: count }}]"
            ),
            format!(
                "xAxis: {{ type: value, show: false }}
    yAxis: {{ type: category, rowHeight: 32, inverse: true }}
    series:
      - type: bar
        barMaxWidth: 16
        encode: {{ x: n, y: {property} }}
        label: {{ show: true, position: right }}"
            ),
        ),
        Starter::Query => (
            "query:
      sql: |
        SELECT 'A' AS label, 3 AS value
        UNION ALL SELECT 'B', 5"
                .to_string(),
            "xAxis: { type: category }
    yAxis: { type: value }
    series:
      - { type: bar, barMaxWidth: 48, encode: { x: label, y: value } }"
                .to_string(),
        ),
    };
    format!(
        "apiVersion: pnex.io/v1
kind: Chart
metadata: {{ name: {key} }}
spec:
  name: {}
  data:
    {data}
  echarts:
    tooltip: {{}}
    grid: {{ left: 8, right: 48, top: 16, bottom: 8 }}
    {axes}
",
        text(name.trim())
    )
}

/// Walks an option wherever ECharts nests another one (`baseOption`, `options`,
/// `media`).
fn check_option(out: &mut Vec<ChartViolation>, path: &str, option: &Map<String, Value>) {
    for (key, v) in option {
        let at = format!("{path}.{key}");
        match key.as_str() {
            "dataset" => {
                for (p, d) in each(&at, v) {
                    if d.contains_key("source") {
                        out.push(ChartViolation::new(
                            format!("{p}.source"),
                            err_codes::CHART_INLINE_DATA,
                        ));
                    }
                }
            }
            "series" => {
                for (p, s) in each(&at, v) {
                    check_series(out, &p, s);
                }
            }
            // ECharts writes its title and labels as HTML (R11).
            "dataView" => out.push(ChartViolation::new(&at, "not_allowed")),
            _ => {}
        }
        check_value(out, &at, v);
    }
}

fn check_value(out: &mut Vec<ChartViolation>, path: &str, v: &Value) {
    match v {
        Value::String(s) if is_external(s) => {
            out.push(ChartViolation::new(path, err_codes::CHART_EXTERNAL_URL));
        }
        Value::Array(items) => {
            for (i, item) in items.iter().enumerate() {
                check_value(out, &format!("{path}.{i}"), item);
            }
        }
        Value::Object(o) => check_option(out, path, o),
        _ => {}
    }
}

/// The objects of a component written alone or as a list, with their path.
fn each<'a>(path: &str, v: &'a Value) -> Vec<(String, &'a Map<String, Value>)> {
    match v {
        Value::Object(o) => vec![(path.to_string(), o)],
        Value::Array(items) => items
            .iter()
            .enumerate()
            .filter_map(|(i, v)| Some((format!("{path}.{i}"), v.as_object()?)))
            .collect(),
        _ => Vec::new(),
    }
}

fn check_series(out: &mut Vec<ChartViolation>, path: &str, s: &Map<String, Value>) {
    // `nodes`, `links` and `edges` are the rows of a sankey or a graph.
    for field in ["data", "nodes", "links", "edges"] {
        if s.contains_key(field) {
            out.push(ChartViolation::new(
                format!("{path}.{field}"),
                err_codes::CHART_INLINE_DATA,
            ));
        }
    }
    let kind = s.get("type").and_then(Value::as_str).unwrap_or_default();
    if kind.is_empty() {
        out.push(ChartViolation::new(format!("{path}.type"), "required"));
    }
    let (link, tree) = (LINK_TYPES.contains(&kind), PATH_TYPES.contains(&kind));
    let at = format!("{path}.rows");
    let Some(rows) = s.get("rows") else {
        if link || tree {
            out.push(ChartViolation::new(at, "required"));
        }
        return;
    };
    let column = |v: &Value| v.as_str().is_some_and(|c| !c.trim().is_empty());
    let fields: &[&str] = match (link, tree) {
        (true, _) => &["source", "target", "value"],
        (_, true) => &["path", "value"],
        _ => {
            out.push(ChartViolation::new(at, err_codes::CHART_ROWS_TYPE));
            return;
        }
    };
    let ok = rows.as_object().is_some_and(|r| {
        r.len() == fields.len()
            && fields.iter().all(|f| match (*f, r.get(*f)) {
                ("path", Some(Value::Array(p))) => !p.is_empty() && p.iter().all(column),
                ("path", _) | (_, None) => false,
                (_, Some(v)) => column(v),
            })
    });
    if !ok {
        let token = format!("fields:{}", fields.join(","));
        out.push(ChartViolation::new(at, token));
    }
}

/// Whether a browser could load or open `s` (R8). A browser drops blanks and
/// control characters in a URL and reads `\` as `/`.
fn is_external(s: &str) -> bool {
    let s: String = s
        .chars()
        .filter(|c| !c.is_whitespace() && !c.is_control())
        .map(|c| {
            if c == '\\' {
                '/'
            } else {
                c.to_ascii_lowercase()
            }
        })
        .collect();
    ["image://", "http://", "https://"]
        .iter()
        .any(|u| s.contains(u))
        || ["//", "http:", "https:", "javascript:"]
            .iter()
            .any(|u| s.starts_with(u))
}

// ─────────────────────────────── API DTOs ───────────────────────────────

/// A chart of the org, or of a pack it installed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Chart {
    /// A UUID, or `<pack>.<key>` for a pack's chart.
    pub id: String,
    /// `metadata.name`, what a dashboard names; `<pack>/<name>` for a pack's chart.
    pub key: String,
    /// The pack it comes from: read only, it follows its pack.
    pub pack: Option<String>,
    pub name: String,
    /// The name by language.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub names: BTreeMap<String, String>,
    pub description: String,
    /// The latest version of an org's chart.
    pub current_version_number: Option<i32>,
    /// The YAML text, as it was written.
    pub document: String,
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub updated_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct CreateChart {
    /// The document, in YAML; its `metadata.name` is the key of the chart.
    pub document: String,
}

/// The next version, written over the one that was read.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct UpdateChart {
    pub expected_version_number: i32,
    pub document: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ChartVersion {
    pub version_number: i32,
    pub document: String,
    /// Who wrote this version, and its review (ontology.md D1066).
    pub provenance: crate::provenance::Provenance,
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub created_at: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const BAR: &str = r#"
apiVersion: pnex.io/v1
kind: Chart
metadata: { name: revenue_by_region }
spec:
  name: Revenue by region
  names: {fr: "Par region"}
  data:
    query:
      params:
        - { name: since, type: date }
      sql: >-
        SELECT region, SUM(amount) AS revenue FROM sales_orders
        WHERE ordered_at >= {{since}} GROUP BY region
    params: { since: "2026-01-01" }
    refresh_s: 300
  echarts:
    dataset: {}
    tooltip: { trigger: axis }
    xAxis: { type: category, data: [a, b] }
    series:
      - { type: bar, encode: { x: region, y: revenue }, markLine: { data: [{ type: average }] } }
"#;

    /// A chart named `n` with these fields in its `spec`.
    fn manifest(spec: &str) -> String {
        let spec = spec.replace('\n', "\n  ");
        format!("apiVersion: pnex.io/v1\nkind: Chart\nmetadata: {{ name: k }}\nspec:\n  name: n\n  {spec}\n")
    }

    /// The violations of a chart with this `data` and this renderer.
    fn wrong(data: &str, render: &str) -> Vec<(String, String)> {
        let yaml = manifest(&format!("data: {data}\n{render}"));
        parse(&yaml)
            .err()
            .unwrap_or_default()
            .into_iter()
            .map(|v| (v.path, v.token))
            .collect()
    }

    fn one(path: &str, token: &str) -> Vec<(String, String)> {
        vec![(path.into(), token.into())]
    }

    const NAMED: &str = "{ query: markets/moves }";
    const LINE: &str = "echarts: { series: [{ type: line }] }";

    #[test]
    fn a_starter_is_a_valid_chart() {
        let query = parse(&starter("Ventes: \"2026\" #1", Starter::Query)).unwrap();
        assert_eq!(query.metadata.name, "ventes_2026_1");
        assert_eq!(query.spec.name, "Ventes: \"2026\" #1");
        let (device, metric) = ("esp-1", "temperature");
        let series = parse(&starter("Salon", Starter::Series { device, metric })).unwrap();
        let source = series.spec.data.source.unwrap();
        assert_eq!(
            (source.metric.as_str(), source.device_id.as_str()),
            (metric, device)
        );
        let (type_key, property) = ("deal", "stage");
        let objects = parse(&starter("Deals", Starter::Objects { type_key, property })).unwrap();
        let objects = objects.spec.data.source.unwrap().objects.unwrap();
        assert_eq!(objects.group_by[0].property.as_deref(), Some(property));
    }

    #[test]
    fn the_forms_of_the_spec_are_read() {
        assert!(matches!(
            parse(BAR).unwrap().spec.data.query,
            Some(ChartQuery::Inline(_))
        ));
        let source =
            "{ source: { metric: temperature, device_id: 01234567-89ab-cdef-0123-456789abcdef, window: 24h } }";
        let by_stage = "{ source: { metric: \"\", device_id: \"\", window: 1h, objects: { object_set: open, \
             group_by: [{ property: stage }, { property: source }], metrics: [{ key: n, op: count }] } } }";
        let stages = "{ source: { metric: \"\", device_id: \"\", window: 1h, \
             objects: { transitions: { type_key: deal, property: stage } } } }";
        let slices = "{ source: { metric: temperature, device_id: 01234567-89ab-cdef-0123-456789abcdef, window: 24h }, \
             aggregate: { op: avg, window: 7d, buckets: { mode: slices, bounds: [\"00:00\", \"08:00\", \"20:00\"] } } }";
        let view =
            "perspective: { plugin: Datagrid, group_by: [region], aggregates: { revenue: sum } }";
        for (data, render) in [
            (NAMED, LINE),
            (source, LINE),
            (by_stage, "emits: { stage_key: stage }\necharts: { series: [{ type: bar }] }"),
            (stages, LINE),
            (slices, LINE),
            (NAMED, view),
            (
                "{ query: a/b, params: { region: $region } }",
                "emits: { region: region }\necharts: { series: { type: sankey, rows: { source: a, target: b, value: c } } }",
            ),
            (
                NAMED,
                "echarts: { series: [{ type: treemap, rows: { path: [a, b], value: c } }] }",
            ),
        ] {
            assert_eq!(wrong(data, render), vec![], "{data} {render}");
        }
    }

    #[test]
    fn the_manifest_says_its_version_and_kind() {
        let yaml = manifest(&format!("data: {NAMED}\n{LINE}"));
        let v = |yaml: &str| parse(yaml).unwrap_err()[0].clone();
        assert_eq!(
            v(&yaml.replace("pnex.io/v1", "v2")),
            ChartViolation::new("apiVersion", "expected:pnex.io/v1")
        );
        assert_eq!(
            v(&yaml.replace("kind: Chart", "kind: Flow")),
            ChartViolation::new("kind", "expected:Chart")
        );
        assert_eq!(v(&format!("{yaml}status: {{}}\n")).token, "yaml");
    }

    #[test]
    fn a_column_named_y_is_no_boolean() {
        let yaml = manifest("data: { query: a/b }\necharts: { encode: { y: y } }");
        let option = parse(&yaml).unwrap().spec.echarts.unwrap();
        assert_eq!(option["encode"]["y"], Value::from("y"));
    }

    #[test]
    fn one_renderer_and_one_data_form() {
        assert_eq!(wrong("{}", LINE), one("spec.data", "one_of:query,source"));
        assert_eq!(wrong(NAMED, ""), one("spec", "one_of:echarts,perspective"));
        assert_eq!(
            wrong(NAMED, &format!("{LINE}\nperspective: {{}}")),
            one("spec", "one_of:echarts,perspective")
        );
        assert_eq!(wrong(NAMED, "other: 1"), one("document", "yaml"));
        assert_eq!(
            wrong("{ query: a/b, refresh_s: 5 }", LINE),
            one("spec.data.refresh_s", "min:60")
        );
    }

    #[test]
    fn rows_are_refused_wherever_echarts_reads_them() {
        for (render, path) in [
            ("dataset: { source: [[1]] }", "spec.echarts.dataset.source"),
            (
                "dataset: [{}, { source: [] }]",
                "spec.echarts.dataset.1.source",
            ),
            (
                "series: { type: bar, data: [1] }",
                "spec.echarts.series.data",
            ),
            (
                "baseOption: { series: [{ type: bar, data: [1] }] }",
                "spec.echarts.baseOption.series.0.data",
            ),
            (
                "options: [{ series: [{ type: bar, data: [1] }] }]",
                "spec.echarts.options.0.series.0.data",
            ),
            (
                "series: [{ type: graph, links: [], rows: { source: a, target: b, value: c } }]",
                "spec.echarts.series.0.links",
            ),
        ] {
            assert_eq!(
                wrong(NAMED, &format!("echarts: {{ {render} }}")),
                one(path, "chart-inline-data"),
                "{render}"
            );
        }
    }

    #[test]
    fn nothing_a_browser_loads_or_writes_as_html() {
        for s in [
            "image://x.png",
            "see HTTPS://example.com",
            "//example.com/x",
            "/\\\\example.com/x",
            "https:example.com",
            "java\\tscript:alert(1)",
        ] {
            assert_eq!(
                wrong(NAMED, &format!("echarts: {{ title: {{ link: \"{s}\" }} }}")),
                one("spec.echarts.title.link", "chart-external-url"),
                "{s}"
            );
        }
        assert_eq!(
            wrong(NAMED, "echarts: { toolbox: { feature: { dataView: {} } } }"),
            one("spec.echarts.toolbox.feature.dataView", "not_allowed")
        );
        assert_eq!(
            wrong(NAMED, "echarts: { title: { text: \"Ratio: a/b // c\" } }"),
            vec![]
        );
    }

    #[test]
    fn rows_name_columns_on_the_types_that_need_them() {
        let series = |s: &str| wrong(NAMED, &format!("echarts: {{ series: [{{ {s} }}] }}"));
        let at = "spec.echarts.series.0.rows";
        assert_eq!(
            series("type: bar, rows: { source: a, target: b, value: c }"),
            one(at, "chart-rows-type")
        );
        assert_eq!(series("type: sankey"), one(at, "required"));
        assert_eq!(
            series("type: sankey, rows: { source: a, target: b }"),
            one(at, "fields:source,target,value")
        );
        assert_eq!(
            series("type: tree, rows: { path: [], value: c }"),
            one(at, "fields:path,value")
        );
    }

    #[test]
    fn an_inline_query_follows_the_rules_of_a_named_one() {
        let sql = "params: [{ name: n, type: integer }], sql: \"SELECT {{n}} AS n\"";
        let with =
            |params: &str| wrong(&format!("{{ query: {{ {sql} }}, params: {params} }}"), LINE);
        assert_eq!(with("{ n: 3 }"), vec![]);
        assert_eq!(with("{ n: $n }"), vec![]);
        assert_eq!(with("{ n: x }"), one("spec.data.params.n", "invalid"));
        assert_eq!(with("{}"), one("spec.data.params.n", "required"));
        assert_eq!(with("{ n: 1, m: 2 }"), one("spec.data.params.m", "unknown"));
        assert_eq!(
            with("{ n: 1, m: $m }"),
            one("spec.data.params.m", "invalid")
        );
        assert_eq!(
            wrong("{ query: { sql: \"DELETE FROM t\" } }", LINE),
            one("spec.data.query.sql", "select_only")
        );
        assert_eq!(
            wrong("{ query: { name: x, sql: \"SELECT 1\" } }", LINE),
            one("document", "yaml")
        );
    }

    #[test]
    fn a_parameter_reads_its_filter() {
        let params = json!({ "from": "2026-01-01", "region": "$region", "kind": "$kind" });
        let data = ChartData {
            query: None,
            source: None,
            aggregate: None,
            params: params.as_object().unwrap().clone(),
            refresh_s: None,
        };
        let filters = json!({ "region": "North", "other": 1 });
        assert_eq!(
            Value::Object(data.params_with(filters.as_object().unwrap())),
            json!({ "from": "2026-01-01", "region": "North" })
        );
    }
}
