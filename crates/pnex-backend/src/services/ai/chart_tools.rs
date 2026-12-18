//! Chart tools of the assistant (viz.md D1179): it reads the charts of the org and of its
//! packs, and writes those of the org through the service of the HTTP routes. A query of a
//! chart reads the Tables or names a saved request: the call of a connector stays written
//! by a person (D1167).

use pnex_core::chart::Chart;
use pnex_core::err_codes;
use serde_json::{json, Value};
use uuid::Uuid;

use super::provider::ToolSpec;
use super::tools::{count, internal, shown, trace, ToolDef, ToolDeps, ToolError, ToolOutcome};
use crate::services::charts::{self, ChartError};

fn text_arg<'a>(args: &'a Value, name: &str) -> Result<&'a str, ToolError> {
    args.get(name)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("argument '{name}' missing").into())
}

fn chart_error(e: ChartError) -> ToolError {
    let coded = |code, message: String, args| ToolError {
        message,
        code: Some(code),
        args,
    };
    match e {
        ChartError::Invalid(v) => {
            let found: Vec<String> = v
                .iter()
                .map(|v| format!("{}: {}", v.path, v.token))
                .collect();
            coded(
                err_codes::CHART_INVALID,
                format!("the document is refused: {}", found.join("; ")),
                None,
            )
        }
        ChartError::NotFound => coded(
            err_codes::CHART_NOT_FOUND,
            "chart not found: take its id from list_charts (a chart of a pack is read only)".into(),
            None,
        ),
        ChartError::KeyTaken => coded(
            err_codes::CHART_KEY_TAKEN,
            "a chart already has this metadata.name: change it, or update that chart".into(),
            None,
        ),
        ChartError::VersionConflict { expected, current } => coded(
            err_codes::CHART_VERSION_CONFLICT,
            format!("the chart is at version {current}, not {expected}: read it again with get_chart and redo the change"),
            Some(json!({ "expected": expected.to_string(), "current": current.to_string() })),
        ),
        ChartError::ConnectorQuery => {
            "a query written in a chart reads the Tables only; for a connector, name a saved request instead"
                .into()
        }
        ChartError::Db(e) => internal("reading or saving the chart")(e),
    }
}

fn saved(c: Chart) -> ToolOutcome {
    ToolOutcome {
        value: json!({ "id": c.id, "key": c.key, "name": c.name, "version": c.current_version_number }),
        flow_id: None,
    }
}

pub async fn list_charts(deps: &ToolDeps<'_>) -> Result<ToolOutcome, ToolError> {
    let all = charts::list(deps.db, deps.org_id)
        .await
        .map_err(chart_error)?;
    let rows: Vec<Value> = all
        .into_iter()
        .map(|c| {
            json!({ "id": c.id, "key": c.key, "name": c.name, "description": c.description, "version": c.current_version_number })
        })
        .collect();
    Ok(ToolOutcome {
        value: json!({ "charts": rows }),
        flow_id: None,
    })
}

pub async fn get_chart(deps: &ToolDeps<'_>, args: &Value) -> Result<ToolOutcome, ToolError> {
    let c = charts::get(deps.db, deps.org_id, text_arg(args, "chart_id")?)
        .await
        .map_err(chart_error)?;
    Ok(ToolOutcome {
        value: json!({ "id": c.id, "key": c.key, "name": c.name, "version": c.current_version_number, "document": c.document }),
        flow_id: None,
    })
}

pub async fn create_chart(deps: &ToolDeps<'_>, args: &Value) -> Result<ToolOutcome, ToolError> {
    let document = text_arg(args, "document")?;
    charts::create(deps.db, deps.org_id, &deps.prov, document, false)
        .await
        .map(saved)
        .map_err(chart_error)
}

pub async fn update_chart(deps: &ToolDeps<'_>, args: &Value) -> Result<ToolOutcome, ToolError> {
    let id = Uuid::parse_str(text_arg(args, "chart_id")?)
        .map_err(|_| chart_error(ChartError::NotFound))?;
    let expected = args
        .get("expected_version")
        .and_then(Value::as_i64)
        .and_then(|v| i32::try_from(v).ok())
        .ok_or_else(|| ToolError::from("argument 'expected_version' missing"))?;
    let document = text_arg(args, "document")?;
    charts::update(
        deps.db,
        deps.org_id,
        &deps.prov,
        id,
        expected,
        document,
        false,
    )
    .await
    .map(saved)
    .map_err(chart_error)
}

pub(super) fn tools() -> Vec<ToolDef> {
    vec![
        ToolDef {
            spec: ToolSpec {
                name: "list_charts",
                description: "Lists the charts as code of the organization and of its packs (id, key, name, version). A chart without a version belongs to a pack: read only. A dashboard shows a chart with a widget of type `chart` whose options.chart is its key.",
                input_schema: json!({"type": "object", "properties": {}, "required": []}),
            },
            summary: |v| {
                let n = count(&v["charts"]);
                trace("ai-trace-charts", json!({"count": n}), format!("{n} chart(s)"))
            },
        },
        ToolDef {
            spec: ToolSpec {
                name: "get_chart",
                description: "The YAML document of a chart and its version. Read one before writing a chart: it shows the form of a document.",
                input_schema: json!({
                    "type": "object",
                    "properties": {"chart_id": {"type": "string", "description": "id of list_charts"}},
                    "required": ["chart_id"]
                }),
            },
            summary: |v| {
                let (name, version) = (shown(&v["name"]), shown(&v["version"]));
                trace(
                    "ai-trace-chart",
                    json!({"name": name, "version": version}),
                    format!("chart \"{name}\" v{version}"),
                )
            },
        },
        ToolDef {
            spec: ToolSpec {
                name: "create_chart",
                description: "Creates a chart from its whole YAML document (apiVersion: pnex.io/v1, kind: Chart, metadata.name, spec with name, data and echarts). Read the card `charts` with read_knowledge first. data carries a query on the Tables, the name of a saved request, or a live source; echarts is an Apache ECharts option without any row, address, image or function, and encode ties the columns to the axes. Then place it with a `chart` widget.",
                input_schema: json!({
                    "type": "object",
                    "properties": {"document": {"type": "string", "description": "the YAML text"}},
                    "required": ["document"]
                }),
            },
            summary: |v| {
                let name = shown(&v["name"]);
                trace(
                    "ai-trace-chart-created",
                    json!({"name": name}),
                    format!("chart \"{name}\" created"),
                )
            },
        },
        ToolDef {
            spec: ToolSpec {
                name: "update_chart",
                description: "Saves a new version of a chart of the organization: every dashboard that shows it follows at once. Pass the version read with get_chart as expected_version (conflict: read again and redo) and the whole document, comments kept. metadata.name cannot change. No deletion.",
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "chart_id": {"type": "string"},
                        "expected_version": {"type": "integer"},
                        "document": {"type": "string", "description": "the whole YAML text of the new version"}
                    },
                    "required": ["chart_id", "expected_version", "document"]
                }),
            },
            summary: |v| {
                let (name, version) = (shown(&v["name"]), shown(&v["version"]));
                trace(
                    "ai-trace-chart-saved",
                    json!({"name": name, "version": version}),
                    format!("chart \"{name}\" saved, v{version}"),
                )
            },
        },
    ]
}
