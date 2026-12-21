//! Detection rule tools of the assistant (detection-rules.md D1455, D1460): it reads the
//! rules of the org, writes drafts and tries them on an event. A person turns a rule on.

use pnex_core::detection::DetectionRule;
use pnex_core::err_codes;
use serde_json::{json, Value};
use uuid::Uuid;

use super::provider::ToolSpec;
use super::tools::{count, internal, shown, trace, ToolDef, ToolDeps, ToolError, ToolOutcome};
use crate::services::detection_exceptions;
use crate::services::detection_rules::{self, DetectionError, Filter};

fn text_arg<'a>(args: &'a Value, name: &str) -> Result<&'a str, ToolError> {
    args.get(name)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("argument '{name}' missing").into())
}

fn rule_error(e: DetectionError) -> ToolError {
    let coded = |code, message: String, args| ToolError {
        message,
        code: Some(code),
        args,
    };
    match e {
        DetectionError::Invalid(v) => {
            let found: Vec<String> = v
                .iter()
                .map(|v| {
                    let why = v.message.as_deref().unwrap_or_default();
                    format!("{}: {} {why}", v.path, v.code)
                })
                .collect();
            coded(
                err_codes::DETECTION_RULE_INVALID,
                format!("the document is refused: {}", found.join("; ")),
                None,
            )
        }
        DetectionError::NotFound => coded(
            err_codes::DETECTION_RULE_NOT_FOUND,
            "detection rule not found: take its id from list_detection_rules".into(),
            None,
        ),
        DetectionError::KeyTaken => coded(
            err_codes::DETECTION_RULE_KEY_TAKEN,
            "a detection rule already has this metadata.name: change it, or update that rule".into(),
            None,
        ),
        DetectionError::TooMany => coded(
            err_codes::DETECTION_RULE_LIMIT,
            "the organization has as many detection rules as it may".into(),
            None,
        ),
        DetectionError::Busy => coded(
            err_codes::DETECTION_RULES_BUSY,
            "the detection rules of the organization are busy: try again in a moment".into(),
            None,
        ),
        DetectionError::VersionConflict { expected, current } => coded(
            err_codes::DETECTION_RULE_VERSION_CONFLICT,
            format!("the rule is at version {current}, not {expected}: read it again with get_detection_rule and redo the change"),
            Some(json!({ "expected": expected.to_string(), "current": current.to_string() })),
        ),
        // No tool changes several rules at once.
        DetectionError::Changed { expected, current } => coded(
            err_codes::DETECTION_RULES_CHANGED,
            format!("{current} rules answer these filters, not {expected}"),
            None,
        ),
        DetectionError::Unproven {
            found,
            people,
            cases,
        } => coded(
            err_codes::DETECTION_EXCEPTION_UNPROVEN,
            format!(
                "an exception cites 3 rejected findings of the rule at least, from 2 people, and the rule needs a test case it must find: here {found} findings, {people} people, {cases} test cases"
            ),
            Some(json!({ "found": found.to_string(), "people": people.to_string(), "cases": cases.to_string() })),
        ),
        DetectionError::Db(e) => internal("reading or saving the detection rule")(e),
    }
}

fn out(value: Value) -> ToolOutcome {
    ToolOutcome {
        value,
        flow_id: None,
    }
}

fn saved(r: DetectionRule) -> ToolOutcome {
    out(json!({ "id": r.id, "key": r.key, "name": r.name, "version": r.current_version_number }))
}

pub async fn list(deps: &ToolDeps<'_>, args: &Value) -> Result<ToolOutcome, ToolError> {
    let filter = Filter {
        search: args["search"].as_str().unwrap_or_default().to_string(),
        ..Filter::default()
    };
    let (total, rows) = detection_rules::list(deps.db, deps.org_id, &filter, 50, 0)
        .await
        .map_err(rule_error)?;
    let rows: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            json!({ "id": r.id, "name": r.name, "enabled": r.enabled, "level": r.level, "source": r.source, "tags": r.tags, "version": r.current_version_number })
        })
        .collect();
    Ok(out(json!({ "total": total, "rules": rows })))
}

pub async fn get(deps: &ToolDeps<'_>, args: &Value) -> Result<ToolOutcome, ToolError> {
    let r = detection_rules::get(deps.db, deps.org_id, text_arg(args, "rule_id")?)
        .await
        .map_err(rule_error)?;
    Ok(out(
        json!({ "id": r.id, "name": r.name, "enabled": r.enabled, "version": r.current_version_number, "document": r.document }),
    ))
}

pub async fn create(deps: &ToolDeps<'_>, args: &Value) -> Result<ToolOutcome, ToolError> {
    let document = text_arg(args, "document")?;
    detection_rules::create(deps.db, deps.org_id, &deps.prov, document, false)
        .await
        .map(saved)
        .map_err(rule_error)
}

pub async fn update(deps: &ToolDeps<'_>, args: &Value) -> Result<ToolOutcome, ToolError> {
    let id = Uuid::parse_str(text_arg(args, "rule_id")?)
        .map_err(|_| rule_error(DetectionError::NotFound))?;
    let expected = args
        .get("expected_version")
        .and_then(Value::as_i64)
        .and_then(|v| i32::try_from(v).ok())
        .ok_or_else(|| ToolError::from("argument 'expected_version' missing"))?;
    let text = text_arg(args, "document")?;
    detection_rules::update(deps.db, deps.org_id, &deps.prov, id, expected, text, false)
        .await
        .map(saved)
        .map_err(rule_error)
}

pub async fn rejected(deps: &ToolDeps<'_>, args: &Value) -> Result<ToolOutcome, ToolError> {
    let rule = text_arg(args, "rule_id")?;
    let found = detection_exceptions::rejected(deps.db, deps.org_id, rule)
        .await
        .map_err(rule_error)?;
    Ok(out(json!({ "rejected": found })))
}

/// A proposal a person decides on; the server checks the evidence and the test cases.
pub async fn propose_exception(
    deps: &ToolDeps<'_>,
    args: &Value,
) -> Result<ToolOutcome, ToolError> {
    let rule = text_arg(args, "rule_id")?;
    let ask = json!({ "exception": args["exception"], "rejected": args["rejected"] });
    let ask = serde_json::from_value(ask).map_err(|e| {
        ToolError::from(format!("arguments refused: {e}: exception holds reason, until and filter; rejected holds ids of list_rejected_findings"))
    })?;
    let origin = &deps.prov.source_ref;
    let done = detection_exceptions::propose(deps.db, deps.org_id, origin, rule, ask)
        .await
        .map_err(rule_error)?;
    Ok(out(json!(done)))
}

pub async fn test(deps: &ToolDeps<'_>, args: &Value) -> Result<ToolOutcome, ToolError> {
    let event = args
        .get("event")
        .filter(|e| e.is_object())
        .ok_or_else(|| ToolError::from("argument 'event' missing: one event, a JSON object"))?;
    let found = detection_rules::test(
        deps.org_id,
        text_arg(args, "document")?.to_string(),
        event.clone(),
    )
    .await
    .map_err(rule_error)?;
    Ok(out(json!(found)))
}

pub(super) fn tools() -> Vec<ToolDef> {
    let document = json!({"type": "string", "description": "the whole YAML text: the manifest, or a Sigma rule alone"});
    vec![
        ToolDef {
            spec: ToolSpec {
                name: "list_detection_rules",
                description: "Lists up to 50 detection rules of the organization (id, title, on or off, severity, the events they read, ATT&CK tags) and their total. `search` reads the title, the key and the source.",
                input_schema: json!({"type": "object", "properties": {"search": {"type": "string"}}, "required": []}),
            },
            summary: |v| {
                let n = count(&v["rules"]);
                trace("ai-trace-detection-rules", json!({"count": n}), format!("{n} detection rule(s)"))
            },
        },
        ToolDef {
            spec: ToolSpec {
                name: "get_detection_rule",
                description: "The YAML document of a detection rule and its version. `spec.rule` is a Sigma rule.",
                input_schema: json!({
                    "type": "object",
                    "properties": {"rule_id": {"type": "string", "description": "id of list_detection_rules"}},
                    "required": ["rule_id"]
                }),
            },
            summary: |v| {
                let (name, version) = (shown(&v["name"]), shown(&v["version"]));
                trace(
                    "ai-trace-detection-rule",
                    json!({"name": name, "version": version}),
                    format!("detection rule \"{name}\" v{version}"),
                )
            },
        },
        ToolDef {
            spec: ToolSpec {
                name: "test_detection_rule",
                description: "Tries a detection rule on one event, without saving either: whether it matches, the values that made it match, and the fields it reads that the event does not carry. Try a rule on an event that must match and on one that must not before create_detection_rule.",
                input_schema: json!({
                    "type": "object",
                    "properties": {"document": document.clone(), "event": {"type": "object", "description": "one event, as its source writes it"}},
                    "required": ["document", "event"]
                }),
            },
            summary: |v| match v["matched"] == true {
                true => trace("ai-trace-detection-match", json!({}), "the rule matches".into()),
                false => trace("ai-trace-detection-no-match", json!({}), "the rule does not match".into()),
            },
        },
        ToolDef {
            spec: ToolSpec {
                name: "create_detection_rule",
                description: "Saves a draft of a detection rule from a Sigma rule (title, logsource, detection, level, and the author). Read the card `detection-rules` with read_knowledge first. It stays off: a person reads it, then turns it on.",
                input_schema: json!({
                    "type": "object",
                    "properties": {"document": document.clone()},
                    "required": ["document"]
                }),
            },
            summary: |v| {
                let name = shown(&v["name"]);
                trace(
                    "ai-trace-detection-rule-created",
                    json!({"name": name}),
                    format!("detection rule \"{name}\" created"),
                )
            },
        },
        ToolDef {
            spec: ToolSpec {
                name: "list_rejected_findings",
                description: "The findings of a detection rule that people rejected in To validate, the newest first: id, title, reason, who decided (a user id) and when. An exception proposed with propose_detection_exception cites them.",
                input_schema: json!({
                    "type": "object",
                    "properties": {"rule_id": {"type": "string", "description": "id of list_detection_rules"}},
                    "required": ["rule_id"]
                }),
            },
            summary: |v| {
                let n = count(&v["rejected"]);
                trace("ai-trace-detection-rejected", json!({"count": n}), format!("{n} rejected finding(s)"))
            },
        },
        ToolDef {
            spec: ToolSpec {
                name: "propose_detection_exception",
                description: "Proposes an exception to a detection rule, which a person accepts in To validate. Cite in `rejected` the ids of list_rejected_findings: 3 at least, from 2 people, whose reasons the exception answers. The rule must hold a test case it must find, and every test case of the rule must pass with the exception: keep the filter as narrow as the reasons say. Read the card `detection-rules` first.",
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "rule_id": {"type": "string"},
                        "exception": {"type": "object", "description": "reason, until (last day, 2027-03-20, optional) and filter: a Sigma filter section with a selection and `condition: not selection`"},
                        "rejected": {"type": "array", "items": {"type": "string"}}
                    },
                    "required": ["rule_id", "exception", "rejected"]
                }),
            },
            summary: |v| match v["proposal_id"].as_str() {
                Some(_) => trace("ai-trace-detection-exception", json!({}), "exception proposed in To validate".into()),
                None => trace("ai-trace-detection-exception-known", json!({}), "this exception already waits in To validate".into()),
            },
        },
        ToolDef {
            spec: ToolSpec {
                name: "update_detection_rule",
                description: "Saves a new version of a detection rule that is off. Pass the version read with get_detection_rule as expected_version (conflict: read again and redo) and the whole manifest, comments kept. A rule that is on is changed by a person only.",
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "rule_id": {"type": "string"},
                        "expected_version": {"type": "integer"},
                        "document": document
                    },
                    "required": ["rule_id", "expected_version", "document"]
                }),
            },
            summary: |v| {
                let (name, version) = (shown(&v["name"]), shown(&v["version"]));
                trace(
                    "ai-trace-detection-rule-saved",
                    json!({"name": name, "version": version}),
                    format!("detection rule \"{name}\" saved, v{version}"),
                )
            },
        },
    ]
}
