//! Replay of a skill or prompt draft before a person decides (agents.md D1141, a minimal
//! D1033, ai-instructions.md D1175): each cited revision whose input was kept (`input_of`,
//! proposals.md D1148) is a case; the active version and the draft each write it again,
//! and the score is the mean word distance to the text the person kept (0 = the same, 1 =
//! nothing in common). The other instruction of the call stays at its active version.

use loco_rs::app::AppContext;
use pnex_core::vision_ai::{LlmInput, LlmTextRequest};
use sea_orm::{ConnectionTrait, Statement};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::services::ai_instructions::{self, ActiveInstruction};
use pnex_core::ai_instructions::InstructionKind;

/// Cases played per draft: each costs two model calls.
pub const CASES_MAX: usize = 5;

/// The final text and the kept input of a declared-pair revision (`<object>:<final key>`).
async fn case(ctx: &AppContext, org_id: i64, revision_id: &str) -> Option<(String, LlmInput)> {
    let (object, final_key) = revision_id.split_once(':')?;
    let object = Uuid::parse_str(object).ok()?;
    let row = crate::services::ontology::objects::find(&ctx.db, org_id, object)
        .await
        .ok()?;
    let s = crate::services::ontology::schema(&ctx.db, org_id)
        .await
        .ok()?;
    let def = s.object_type(&row.type_key)?;
    let ai_key = def
        .properties
        .iter()
        .find(|d| d.key == final_key)?
        .final_of
        .as_ref()?;
    let input_key = &def
        .properties
        .iter()
        .find(|d| d.input_of.as_ref() == Some(ai_key))?
        .key;
    let text = |k: &str| {
        row.properties
            .get(k)
            .and_then(Value::as_str)
            .map(String::from)
    };
    let input = serde_json::from_str(&text(input_key)?).ok()?;
    Some((text(final_key)?, input))
}

/// Mean distance of what `played` (a version of an instruction of `kind`) writes on `cases`
/// to their final texts.
async fn score(
    ctx: &AppContext,
    org_id: i64,
    kind: InstructionKind,
    played: &ActiveInstruction,
    cases: &[(String, LlmInput)],
) -> Option<Value> {
    let mut sum = 0.0;
    for (final_text, input) in cases {
        // The other instruction of the call replays at its active version.
        let other = |k: InstructionKind, r: &str| {
            let r = r.to_string();
            async move {
                crate::services::flow_ai::active(ctx, org_id, k, &r)
                    .await
                    .map_err(|e| tracing::warn!(org_id, error = %e, "replay instruction missing"))
                    .ok()
            }
        };
        let (skill, org_prompt) = match kind {
            InstructionKind::Skill => (
                Some(played.clone()),
                other(InstructionKind::Prompt, &input.prompt_ref).await?,
            ),
            InstructionKind::Prompt => (
                other(InstructionKind::Skill, &input.skill).await?,
                Some(played.clone()),
            ),
        };
        let req = LlmTextRequest {
            org_id,
            prompt: input.prompt.clone(),
            prompt_ref: input.prompt_ref.clone(),
            params: input.params.clone(),
            skill: String::new(),
            data: Value::String(input.data.clone()),
            language: input.language.clone(),
            max_chars: input.max_chars,
            provider_id: None,
            // shortcut: the replay's model use is counted under flow 0; give it its own
            // usage source when D1033 campaigns get one.
            flow_id: 0,
            node_id: "skill-replay".into(),
        };
        let out = crate::services::flow_ai::write(ctx, &req, skill, org_prompt)
            .await
            .map_err(|e| tracing::warn!(org_id, error = %e, "skill replay call failed"))
            .ok()?;
        sum += pnex_core::revisions::distance(&pnex_core::revisions::diff(&out.text, final_text));
    }
    Some(json!({ "score": sum / cases.len() as f64, "cases": cases.len() }))
}

/// The score of version `number` of the skill on `cases`.
async fn play(
    ctx: &AppContext,
    org_id: i64,
    id: Uuid,
    name: &str,
    number: i64,
    cases: &[(String, LlmInput)],
) -> Option<Value> {
    let kind = ai_instructions::get(&ctx.db, org_id, id).await.ok()?.kind;
    let v = ai_instructions::version(&ctx.db, org_id, id, number as i32)
        .await
        .ok()?;
    let played = ActiveInstruction {
        id,
        name: name.to_string(),
        number: v.number,
        body: v.body,
        params: v.params,
    };
    score(ctx, org_id, kind, &played, cases).await
}

/// Plays the draft of proposal `pid` and its base version on the cited cases, then writes
/// `values.replay` while the proposal is still open. Nothing to play: `replay` stays null.
pub async fn run(ctx: &AppContext, org_id: i64, pid: Uuid) -> Result<(), sea_orm::DbErr> {
    let pg = sea_orm::DatabaseBackend::Postgres;
    let Some(row) = ctx
        .db
        .query_one_raw(Statement::from_sql_and_values(
            pg,
            "SELECT vals FROM proposals WHERE org_id = $1 AND id = $2 AND kind = 'instruction_version'",
            vec![org_id.into(), pid.into()],
        ))
        .await?
    else {
        return Ok(());
    };
    let vals: Value = row.try_get("", "vals")?;
    let (Some(id), Some(number)) = (
        vals["instruction_id"]
            .as_str()
            .and_then(|s| Uuid::parse_str(s).ok()),
        vals["number"].as_i64(),
    ) else {
        return Ok(());
    };
    let mut ids: Vec<&str> = vals["rules"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|r| r["revision_ids"].as_array().into_iter().flatten())
        .filter_map(Value::as_str)
        .collect();
    ids.dedup();
    let mut cases = Vec::new();
    for rid in ids {
        if cases.len() == CASES_MAX {
            break;
        }
        if let Some(c) = case(ctx, org_id, rid).await {
            cases.push(c);
        }
    }
    if cases.is_empty() {
        return Ok(());
    }
    let name = vals["instruction_name"].as_str().unwrap_or_default();
    let draft = play(ctx, org_id, id, name, number, &cases).await;
    let base = match vals["base_number"].as_i64() {
        Some(n) => play(ctx, org_id, id, name, n, &cases).await,
        None => None,
    };
    if draft.is_none() {
        return Ok(());
    }
    ctx.db
        .execute_raw(Statement::from_sql_and_values(
            pg,
            "UPDATE proposals SET vals = jsonb_set(vals, '{replay}', $3::jsonb) \
             WHERE org_id = $1 AND id = $2 AND status = 'proposed'",
            vec![
                org_id.into(),
                pid.into(),
                json!({ "base": base, "draft": draft }).into(),
            ],
        ))
        .await?;
    Ok(())
}
