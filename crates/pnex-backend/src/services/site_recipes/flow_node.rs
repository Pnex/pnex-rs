//! Website rules played by the `agent_run` node (agents.md D327, D786). The flow
//! runtime is not trusted: each call names its deployed node, whose rule is read from
//! the deployed version, in the node's org. The node answers at once; when the run
//! ends, [`finished`] puts the extracts of a passing run in the media library and
//! publishes the end to the `agent_run_finished` nodes.

use std::collections::BTreeMap;

use loco_rs::app::AppContext;
use pnex_core::agent_chains::{
    AgentRunNodeReply, AgentRunNodeRequest, NODE_PORT_REFUSED, NODE_PORT_STARTED, RULE_BROKE,
    RULE_FAILED, RULE_PASSED,
};
use pnex_core::err_codes;
use pnex_core::flow::FlowNodeKind;
use pnex_core::site_recipe::{RunStatus, STRING_MAX};
use sea_orm::{ConnectionTrait, DatabaseConnection, TransactionTrait};
use serde_json::{json, Value};
use uuid::Uuid;

use super::purpose::Purpose;
use super::{browser, stmt, NewRun, RecipeError};
use crate::services::flow_events;
use crate::services::ontology::flow_nodes::{deployed, NodeError};

fn refused(code: &str, args: Value) -> AgentRunNodeReply {
    AgentRunNodeReply {
        port: NODE_PORT_REFUSED,
        code: Some(code.to_string()),
        args,
        ..Default::default()
    }
}

/// Starts the rule of the deployed `agent_run` node `req.node`; `None` when the node
/// runs an agent instead.
pub async fn start(
    ctx: &AppContext,
    req: &AgentRunNodeRequest,
) -> Result<Option<AgentRunNodeReply>, NodeError> {
    let FlowNodeKind::AgentRun { config } = deployed(&ctx.db, &req.node).await? else {
        return Err(NodeError::NotDeployed);
    };
    if config.recipe_id.is_empty() {
        return Ok(None);
    }
    let org_id = req.node.org_id;
    let unavailable = || refused(err_codes::SITE_RECIPE_UNAVAILABLE, Value::Null);
    let Ok(recipe_id) = Uuid::parse_str(&config.recipe_id) else {
        return Ok(Some(refused(err_codes::SITE_RECIPE_NOT_FOUND, Value::Null)));
    };
    let (recipe, version) = match super::rule(&ctx.db, org_id, recipe_id).await {
        Ok(r) => r,
        Err(RecipeError::NotFound) => {
            return Ok(Some(refused(err_codes::SITE_RECIPE_NOT_FOUND, Value::Null)))
        }
        Err(_) => return Ok(Some(unavailable())),
    };
    // JSON is YAML: the run keeps the text of what it played.
    let yaml = serde_json::to_string(&recipe).expect("recipe serializes");
    let mut params = config.params.clone();
    params.extend(req.params.clone());
    let params: BTreeMap<String, String> = params
        .into_iter()
        .filter(|(k, _)| recipe.params.contains(k))
        .map(|(k, v)| (k, v.chars().take(STRING_MAX).collect()))
        .collect();
    if let Some(missing) = recipe.params.iter().find(|p| !params.contains_key(*p)) {
        return Ok(Some(refused(
            err_codes::SITE_RECIPE_PARAM_MISSING,
            json!({ "param": missing }),
        )));
    }
    // A rule that needs a session plays on a common browser agent (D782): a
    // flow has no person whose own browser it could use.
    let engine = recipe.engine(None);
    if engine == pnex_core::site_recipe::RunEngine::Extension {
        match super::check_extension_run(&ctx.db, org_id).await {
            Ok(()) => {}
            Err(super::StartError::NoAgent) => {
                return Ok(Some(refused(err_codes::SITE_RECIPE_NO_AGENT, Value::Null)))
            }
            Err(super::StartError::DailyCap { max }) => {
                return Ok(Some(refused(
                    err_codes::SITE_RECIPE_DAILY_CAP,
                    json!({ "max": max.to_string() }),
                )))
            }
            Err(_) => return Ok(Some(unavailable())),
        }
    }
    let purpose = Purpose::Flow {
        recipe_id: recipe_id.to_string(),
    };
    let new = NewRun {
        recipe_id: Some(recipe_id),
        recipe_version: Some(version),
        recipe: &recipe,
        yaml: &yaml,
        params: &params,
        trigger: purpose.kind(),
        user_id: None,
        engine,
        purpose: Some(serde_json::to_value(&purpose).unwrap_or_default()),
        flow: Some(&req.node),
    };
    let Ok(started) = super::insert_run(&ctx.db, org_id, &new).await else {
        return Ok(Some(unavailable()));
    };
    if engine == pnex_core::site_recipe::RunEngine::ServerBrowser {
        let run_id = Uuid::parse_str(&started.id).expect("uuid");
        browser::spawn(ctx.clone(), org_id, run_id, recipe, params, None, true);
    }
    Ok(Some(AgentRunNodeReply {
        port: NODE_PORT_STARTED,
        run_id: Some(started.id),
        ..Default::default()
    }))
}

/// Outcome of an ended flow run of the rule: passed, failed again, or broke (failed
/// right after a passing flow run).
pub async fn outcome(
    db: &DatabaseConnection,
    org_id: i64,
    recipe_id: Uuid,
    run_id: Uuid,
    status: RunStatus,
) -> &'static str {
    let previous = previous_flow_status(db, org_id, recipe_id, run_id)
        .await
        .unwrap_or(None);
    match (status, previous) {
        (RunStatus::Ok, _) => RULE_PASSED,
        (_, Some(RunStatus::Ok)) => RULE_BROKE,
        _ => RULE_FAILED,
    }
}

/// The end of a rule run a flow started: a passing run feeds the media library, then
/// the end goes to the `agent_run_finished` nodes with the rule's outcome and extracts.
pub async fn finished(ctx: &AppContext, org_id: i64, run_id: Uuid, recipe_id: Uuid) {
    let Ok(view) = super::run(&ctx.db, org_id, run_id).await else {
        return;
    };
    let outcome = outcome(&ctx.db, org_id, recipe_id, run_id, view.status).await;
    let Ok(Some(row)) = ctx
        .db
        .query_one_raw(stmt(
            "SELECT job_id, plan -> 'params' AS params FROM agent_runs WHERE id = $1 AND org_id = $2",
            vec![run_id.into(), org_id.into()],
        ))
        .await
    else {
        return;
    };
    let Ok(job) = row.try_get::<Uuid>("", "job_id") else {
        return;
    };
    let params: BTreeMap<String, String> = row
        .try_get::<Value>("", "params")
        .ok()
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();
    // A failed run concludes nothing: only a passing one feeds the library.
    let mut outputs = BTreeMap::new();
    if view.status == RunStatus::Ok {
        for e in &view.extracts {
            let alone = view.extracts.len() == 1;
            match publish(
                ctx, org_id, recipe_id, &params, run_id, &view.name, e, alone,
            )
            .await
            {
                Ok((media, _)) => {
                    outputs.insert(e.name.clone(), media.to_string());
                }
                Err(err) => {
                    tracing::warn!(run = %run_id, extract = %e.name, error = %err, "extract not published");
                }
            }
        }
    }
    let end = RuleEnd {
        recipe_id,
        outcome,
        outputs,
        extracts: view
            .extracts
            .into_iter()
            .map(|e| (e.name, e.text))
            .collect(),
    };
    match record_end(&ctx.db, org_id, job, end).await {
        Ok(false) => return,
        Ok(true) => {}
        Err(e) => {
            tracing::warn!(org_id, run = %run_id, error = %e, "rule run end not recorded");
            return;
        }
    }
    let valkey = crate::services::shared_valkey::conn(&ctx.config).await;
    if let Err(e) = flow_events::publish(&ctx.db, valkey, org_id).await {
        tracing::warn!(org_id, run = %run_id, error = %e, "rule run end not published yet");
    }
}

/// What a rule run adds to the end of its agent run.
struct RuleEnd {
    recipe_id: Uuid,
    outcome: &'static str,
    outputs: BTreeMap<String, String>,
    extracts: BTreeMap<String, String>,
}

/// Claims and records the end together (D1294). `false` when it was already claimed.
async fn record_end(
    db: &DatabaseConnection,
    org_id: i64,
    job: Uuid,
    end: RuleEnd,
) -> Result<bool, sea_orm::DbErr> {
    let txn = db.begin().await?;
    let Some(mut event) = crate::services::agent_chains::claim_finished(&txn, org_id, job).await?
    else {
        return Ok(false);
    };
    event.recipe_id = Some(end.recipe_id.to_string());
    event.outcome = Some(end.outcome.to_string());
    event.outputs = end.outputs;
    event.extracts = end.extracts;
    flow_events::record(&txn, org_id, flow_events::AGENT_RUN, &event).await?;
    txn.commit().await?;
    Ok(true)
}

/// Name of a new document: the title of its page, with the extract's name when
/// the run keeps several, else the rule, the extract and the parameters.
fn document_name(
    recipe_name: &str,
    params: &BTreeMap<String, String>,
    e: &pnex_core::site_recipe::RunExtract,
    alone: bool,
) -> String {
    // A title may hold line breaks; its cap leaves room for the extract name.
    let title: String = e
        .title
        .as_deref()
        .unwrap_or_default()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(180)
        .collect();
    let values: Vec<&str> = params.values().map(String::as_str).collect();
    let name = match (title.is_empty(), alone, values.is_empty()) {
        (false, true, _) => title,
        (false, false, _) => format!("{title} · {}", e.name),
        (true, _, true) => format!("{recipe_name} · {}", e.name),
        (true, _, false) => format!("{recipe_name} · {} ({})", e.name, values.join(", ")),
    };
    name.chars().take(255).collect()
}

/// Puts one extract of a passing flow run in the media library: one
/// document per rule, parameters and extract name, a new version only when
/// its content changed (a PDF is the fetched file, else the text as
/// Markdown). Returns the document and its current version.
#[allow(clippy::too_many_arguments)]
async fn publish(
    ctx: &AppContext,
    org_id: i64,
    recipe_id: Uuid,
    params: &BTreeMap<String, String>,
    run_id: Uuid,
    recipe_name: &str,
    e: &pnex_core::site_recipe::RunExtract,
    alone: bool,
) -> Result<(Uuid, i64), String> {
    use crate::models::_entities::media_assets;
    use sea_orm::{ActiveModelTrait, EntityTrait, Set};
    let pdf = match &e.file {
        Some(file) if e.kind == pnex_core::site_recipe::ExtractKind::Pdf => {
            let key = super::file_key(&ctx.db, org_id, run_id, file)
                .await
                .map_err(|_| "run not found".to_string())?
                .ok_or("pdf file gone")?;
            crate::services::artifact_store::S3Config::from_config(&ctx.config)
                .store()?
                .get_bytes(&key)
                .await?
        }
        _ => None,
    };
    let (filename, content_type, bytes) = match pdf {
        Some(b) => (format!("{}.pdf", e.name), "application/pdf", b),
        None => {
            let source = e
                .from
                .as_deref()
                .map(|f| format!("<{f}>\n\n"))
                .unwrap_or_default();
            let md = format!(
                "# {recipe_name} · {}\n\n{source}{}\n",
                e.name,
                e.text.trim()
            );
            (format!("{}.md", e.name), "text/markdown", md.into_bytes())
        }
    };
    let sha = crate::services::media::sha256_hex(&bytes);
    let params_json = serde_json::to_value(params).unwrap_or_default();
    let found = ctx
        .db
        .query_one_raw(stmt(
            "SELECT a.id, v.sha256, v.version_number FROM media_assets a \
             LEFT JOIN media_versions v ON v.id = a.current_version_id \
             WHERE a.org_id = $1 AND a.metadata->>'source' = 'site_recipe' \
             AND a.metadata->>'recipe_id' = $2 AND a.metadata->>'output' = $3 \
             AND a.metadata->'params' = $4 LIMIT 1",
            vec![
                org_id.into(),
                recipe_id.to_string().into(),
                e.name.clone().into(),
                params_json.clone().into(),
            ],
        ))
        .await
        .map_err(|e| e.to_string())?;
    let found = found.map(|r| {
        (
            r.try_get::<Uuid>("", "id").ok(),
            r.try_get::<Option<String>>("", "sha256").ok().flatten(),
            r.try_get::<Option<i64>>("", "version_number")
                .ok()
                .flatten(),
        )
    });
    if let Some((Some(id), Some(old), Some(version))) = &found {
        if *old == sha {
            return Ok((*id, *version));
        }
    }
    let asset = match found.and_then(|f| f.0) {
        Some(id) => media_assets::Entity::find_by_id(id)
            .one(&ctx.db)
            .await
            .map_err(|e| e.to_string())?
            .ok_or("asset gone")?,
        // shortcut: the asset row is written before its first version, like
        // the media upload; a failed write leaves an empty document behind.
        None => media_assets::ActiveModel {
            id: Set(Uuid::new_v4()),
            org_id: Set(org_id),
            kind: Set("document".into()),
            name: Set(document_name(recipe_name, params, e, alone)),
            description: Set(None),
            metadata: Set(Some(json!({
                "source": "site_recipe",
                "recipe_id": recipe_id.to_string(),
                "output": e.name,
                "params": params_json,
                "source_url": e.from,
            }))),
            ..Default::default()
        }
        .insert(&ctx.db)
        .await
        .map_err(|e| e.to_string())?,
    };
    let settings = crate::services::media::MediaSettings::from_config(&ctx.config);
    let version = crate::controllers::media::write_version(
        ctx,
        org_id,
        &asset,
        crate::controllers::media::IncomingVersion {
            filename,
            content_type: content_type.into(),
            note: Some(format!("run {run_id}")),
            bytes: bytes.into(),
            prov: pnex_core::provenance::Provenance::source(format!("import:{run_id}")),
        },
        &settings,
    )
    .await
    .map_err(|e| e.to_string())?;
    Ok((asset.id, version.version_number))
}

/// Status of the previous finished flow run of the recipe (studio runs
/// play drafts: they do not count).
async fn previous_flow_status(
    db: &DatabaseConnection,
    org_id: i64,
    recipe_id: Uuid,
    run_id: Uuid,
) -> Result<Option<RunStatus>, sea_orm::DbErr> {
    let row = db
        .query_one_raw(stmt(
            "SELECT status FROM recipe_runs WHERE org_id = $1 AND recipe_id = $2 \
             AND trigger = 'flow' AND id <> $3 AND finished_at IS NOT NULL \
             AND started_at <= (SELECT started_at FROM recipe_runs WHERE id = $3) \
             ORDER BY started_at DESC LIMIT 1",
            vec![org_id.into(), recipe_id.into(), run_id.into()],
        ))
        .await?;
    Ok(row
        .and_then(|r| r.try_get::<String>("", "status").ok())
        .map(|s| RunStatus::parse(&s)))
}

/// Deploy gate: every `agent_run` node playing a rule names a saved rule of the org.
pub async fn deploy_violations(
    db: &DatabaseConnection,
    org_id: i64,
    graph: &pnex_core::flow::FlowGraph,
) -> Result<Vec<pnex_core::FlowViolation>, sea_orm::DbErr> {
    let mut v = Vec::new();
    for n in &graph.nodes {
        let FlowNodeKind::AgentRun { config } = &n.kind else {
            continue;
        };
        if config.recipe_id.is_empty() {
            continue;
        }
        let Ok(id) = Uuid::parse_str(&config.recipe_id) else {
            continue;
        };
        let found = db
            .query_one_raw(stmt(
                "SELECT 1 AS x FROM pipelines WHERE org_id = $1 AND id = $2",
                vec![org_id.into(), id.into()],
            ))
            .await?;
        if found.is_none() {
            v.push(pnex_core::FlowViolation::new(
                Some(n.id.as_str()),
                "site_recipe_unknown",
                "the navigation rule of this node does not exist in the organization",
            ));
        }
    }
    Ok(v)
}

/// Next cron times listed per recipe.
const NEXT_MAX: usize = 5;

/// Triggers reaching the recipe's nodes in a graph: (cron expressions,
/// repeat intervals). Walks the wires back from each `agent_run` node
/// playing `recipe_id`.
fn triggers(graph: &pnex_core::flow::FlowGraph, recipe_id: &str) -> (Vec<String>, Vec<f64>) {
    use std::collections::HashSet;
    let mut reached: HashSet<&str> = graph
        .nodes
        .iter()
        .filter(|n| matches!(&n.kind, FlowNodeKind::AgentRun { config } if config.recipe_id == recipe_id))
        .map(|n| n.id.as_str())
        .collect();
    loop {
        let before = reached.len();
        for n in &graph.nodes {
            if n.outputs
                .iter()
                .any(|w| w.targets.iter().any(|t| reached.contains(t.as_str())))
            {
                reached.insert(n.id.as_str());
            }
        }
        if reached.len() == before {
            break;
        }
    }
    let (mut cron, mut every) = (Vec::new(), Vec::new());
    for n in graph
        .nodes
        .iter()
        .filter(|n| reached.contains(n.id.as_str()))
    {
        if let FlowNodeKind::Inject { config } = &n.kind {
            if !config.cron.trim().is_empty() {
                cron.push(config.cron.trim().to_string());
            }
            if let Some(s) = config.repeat_secs.filter(|s| *s > 0.0) {
                every.push(s);
            }
        }
    }
    (cron, every)
}

/// Next occurrences of cron expressions after `now`, soonest first
/// (5 or 6 fields, UTC like the flow runtime).
fn next_times(
    crons: &[String],
    now: chrono::DateTime<chrono::Utc>,
) -> Vec<chrono::DateTime<chrono::Utc>> {
    let parser = croner::parser::CronParser::builder()
        .seconds(croner::parser::Seconds::Optional)
        .build();
    // Whole seconds: the occurrences keep the start's sub-second part.
    let now = chrono::Timelike::with_nanosecond(&now, 0).unwrap_or(now);
    let mut out: Vec<_> = crons
        .iter()
        .filter_map(|c| parser.parse(c).ok())
        .flat_map(|c| c.iter_after(now).take(NEXT_MAX).collect::<Vec<_>>())
        .collect();
    out.sort();
    out.dedup();
    out.truncate(NEXT_MAX);
    out
}

/// Deployed flows of the org playing the recipe, and their next runs.
pub async fn schedule(
    db: &DatabaseConnection,
    org_id: i64,
    recipe_id: Uuid,
) -> Result<pnex_core::site_recipe::SiteRecipeSchedule, sea_orm::DbErr> {
    use crate::models::_entities::{flow_versions, flows};
    use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
    let deployed = flows::Entity::find()
        .filter(flows::Column::OrgId.eq(org_id))
        .filter(flows::Column::Status.eq(pnex_core::FLOW_STATUS_DEPLOYED))
        .all(db)
        .await?;
    let version_ids: Vec<i64> = deployed
        .iter()
        .filter_map(|f| f.deployed_version_id)
        .collect();
    let mut graphs: std::collections::HashMap<i64, serde_json::Value> =
        flow_versions::Entity::find()
            .filter(flow_versions::Column::Id.is_in(version_ids))
            .all(db)
            .await?
            .into_iter()
            .map(|v| (v.id, v.graph))
            .collect();
    let id = recipe_id.to_string();
    let mut out = pnex_core::site_recipe::SiteRecipeSchedule::default();
    let mut crons = Vec::new();
    for flow in deployed {
        let Some(raw) = flow.deployed_version_id.and_then(|v| graphs.remove(&v)) else {
            continue;
        };
        let Ok(graph) = serde_json::from_value::<pnex_core::flow::FlowGraph>(raw) else {
            continue;
        };
        if !graph
            .nodes
            .iter()
            .any(|n| matches!(&n.kind, FlowNodeKind::AgentRun { config } if config.recipe_id == id))
        {
            continue;
        }
        let (cron, every_secs) = triggers(&graph, &id);
        crons.extend(cron.iter().cloned());
        out.flows.push(pnex_core::site_recipe::ScheduledFlow {
            flow_id: flow.id,
            name: flow.name,
            cron,
            every_secs,
        });
    }
    out.next = next_times(&crons, chrono::Utc::now())
        .into_iter()
        .map(|t| t.to_rfc3339())
        .collect();
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn a_document_takes_the_title_of_its_page() {
        let e = |title: &str| -> pnex_core::site_recipe::RunExtract {
            serde_json::from_value(json!({
                "name": "body", "kind": "text", "text": "x", "chars": 1, "sha256": "x",
                "title": title }))
            .expect("extract")
        };
        let params = BTreeMap::from([("url".to_string(), "https://example.com/a".to_string())]);
        let name = |title: &str, alone| document_name("article", &params, &e(title), alone);
        assert_eq!(name("Pump\n  recall", true), "Pump recall");
        assert_eq!(name("Pump recall", false), "Pump recall · body");
        assert_eq!(name("  ", true), "article · body (https://example.com/a)");
        assert!(name(&"é".repeat(400), false).ends_with(" · body"));
    }

    #[test]
    fn triggers_are_found_upstream_of_the_recipe_node() {
        let graph: pnex_core::flow::FlowGraph = serde_json::from_value(json!({"nodes": [
            {"id": "i1", "kind": "inject", "config": {"cron": "0 6 * * *"}, "outputs": [{"port": 0, "targets": ["f"]}]},
            {"id": "i2", "kind": "inject", "config": {"repeat_secs": 3600.0}, "outputs": [{"port": 0, "targets": ["s"]}]},
            {"id": "i3", "kind": "inject", "config": {"cron": "*/5 * * * *"}, "outputs": [{"port": 0, "targets": ["d"]}]},
            {"id": "f", "kind": "debug", "outputs": [{"port": 0, "targets": ["s"]}]},
            {"id": "d", "kind": "debug"},
            {"id": "s", "kind": "agent_run", "config": {"recipe_id": "r1"}}
        ]}))
        .expect("graph");
        let (cron, every) = triggers(&graph, "r1");
        assert_eq!(cron, vec!["0 6 * * *".to_string()]);
        assert_eq!(every, vec![3600.0]);
        assert_eq!(triggers(&graph, "other"), (vec![], vec![]));
    }

    #[test]
    fn next_times_merge_crons_soonest_first() {
        let now = chrono::Utc.with_ymd_and_hms(2026, 10, 20, 5, 0, 0).unwrap()
            + chrono::Duration::milliseconds(250);
        let next = next_times(
            &["0 6 * * *".into(), "30 0 6 * * *".into(), "bad".into()],
            now,
        );
        assert_eq!(next.len(), NEXT_MAX);
        assert_eq!(
            next[0],
            chrono::Utc.with_ymd_and_hms(2026, 10, 20, 6, 0, 0).unwrap()
        );
        assert_eq!(
            next[1],
            chrono::Utc
                .with_ymd_and_hms(2026, 10, 20, 6, 0, 30)
                .unwrap()
        );
    }
}
