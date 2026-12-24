//! Revisions of an org (proposals.md D1136): each pair a pack declares (`final_of`) whose
//! two texts are set, and each object proposal accepted with a corrected text. The diff
//! is computed at read time: nothing is stored but the two texts and their marks.

use pnex_core::ontology::schema::PropertyKind;
use pnex_core::revisions::{self, InstructionVersionStats, Revision};
use sea_orm::{ConnectionTrait, DatabaseConnection, DbErr, Statement};
use uuid::Uuid;

use crate::services::ontology::redact::Redaction;
use crate::services::ontology::row_policies;

/// Filters of `GET /revisions`.
#[derive(Debug, Default, Clone)]
pub struct Filter {
    pub instruction_id: Option<Uuid>,
    pub author_id: Option<i64>,
    pub since: Option<chrono::DateTime<chrono::Utc>>,
    /// Only these revisions (the evidence of a skill rule, D1140).
    pub ids: Vec<String>,
}

/// SQL params builder: `$n` of each pushed value.
#[derive(Default)]
struct Params(Vec<sea_orm::Value>);

impl Params {
    fn bind(&mut self, v: impl Into<sea_orm::Value>) -> String {
        self.0.push(v.into());
        format!("${}", self.0.len())
    }
}

/// `WITH r AS (…)`: one row per revision the caller may read, author resolved.
async fn rows_sql(
    db: &DatabaseConnection,
    org_id: i64,
    hide: &Redaction,
    f: &Filter,
    p: &mut Params,
) -> Result<String, DbErr> {
    let s = crate::services::ontology::schema(db, org_id)
        .await
        .map_err(|e| DbErr::Custom(e.to_string()))?;
    let org = p.bind(org_id);
    let mut parts = Vec::new();
    // Text properties a corrected proposal may revise: `type.key`.
    let mut texts = Vec::new();
    for (t, ..) in &s.types {
        let hidden = |key: &str| {
            t.properties
                .iter()
                .find(|d| d.key == key)
                .is_none_or(|d| hide.hides(d.classification))
        };
        for d in &t.properties {
            if matches!(d.kind, PropertyKind::Text { .. }) && !hide.hides(d.classification) {
                texts.push(format!("{}.{}", t.key, d.key));
            }
            let Some(ai) = &d.final_of else { continue };
            if hidden(ai) || hidden(&d.key) || d.final_by.as_deref().is_some_and(hidden) {
                continue;
            }
            let (ty, ai, fin) = (
                p.bind(t.key.clone()),
                p.bind(ai.clone()),
                p.bind(d.key.clone()),
            );
            let by = d
                .final_by
                .clone()
                .map(|k| format!("lower(o.properties->>{})", p.bind(k)))
                .unwrap_or_else(|| "NULL".into());
            parts.push(format!(
                "SELECT o.id::text || ':' || {fin} AS id, o.id::text AS object_id, {ty} AS type_key,
                   {ai} AS ai_key, {fin} AS final_key,
                   o.properties->>{ai} AS ai_text, o.properties->>{fin} AS final_text,
                   o.property_marks->{ai}->>'ai_instruction' AS skill_ref,
                   o.property_marks->{ai}->>'ai_model' AS ai_model,
                   COALESCE((o.property_marks->{ai}->>'at')::timestamptz, o.created_at) AS ai_at,
                   COALESCE((o.property_marks->{fin}->>'at')::timestamptz, o.updated_at) AS final_at,
                   {by} AS author_email,
                   o.property_marks->{fin}->>'source_ref' AS final_src,
                   NULL::bigint AS decided_by
                 FROM objects o
                 WHERE o.org_id = {org} AND o.type_key = {ty}
                   AND o.valid_to IS NULL AND o.erased_at IS NULL
                   AND COALESCE(o.properties->>{ai}, '') <> ''
                   AND COALESCE(o.properties->>{fin}, '') <> ''
                   AND NOT (o.property_marks->{fin} ? 'ai_model')"
            ));
        }
    }
    if !hide.rules().is_empty() {
        let within = row_policies::within(hide.rules(), "o", |v| p.bind(v));
        parts
            .iter_mut()
            .for_each(|q| q.push_str(&format!(" AND {within}")));
    }
    let texts = p.bind(texts);
    parts.push(format!(
        "SELECT 'proposal:' || x.id || ':' || k AS id, COALESCE(x.target_id, x.applied, '') AS object_id,
           x.type_key, k AS ai_key, k AS final_key,
           x.vals->>k AS ai_text, x.correction->>k AS final_text,
           NULL AS skill_ref,
           CASE WHEN x.origin LIKE 'llm:%' THEN substr(x.origin, 5) END AS ai_model,
           x.created_at AS ai_at, x.decided_at AS final_at,
           NULL AS author_email, NULL AS final_src, x.decided_by
         FROM proposals x,
           jsonb_object_keys(CASE WHEN jsonb_typeof(x.correction) = 'object' THEN x.correction END) k
         WHERE x.org_id = {org} AND x.status = 'accepted'
           AND x.kind IN ('object_create', 'object_update')
           -- Only values an AI wrote: a flow's or an import's values are no AI text.
           AND (x.origin LIKE 'llm:%' OR x.origin LIKE 'agent:%' OR x.origin LIKE 'assistant%')
           AND jsonb_typeof(x.correction->k) = 'string' AND jsonb_typeof(x.vals->k) = 'string'
           AND x.vals->>k <> x.correction->>k
           AND (x.type_key || '.' || k) = ANY({texts})"
    ));
    if let (false, Some(q)) = (hide.rules().is_empty(), parts.last_mut()) {
        let within = row_policies::within(hide.rules(), "o", |v| p.bind(v));
        q.push_str(&format!(
            " AND NOT EXISTS (SELECT 1 FROM objects o WHERE NOT ({within}) AND o.id =
               CASE WHEN COALESCE(x.target_id, x.applied) ~ '^[0-9a-f-]{{36}}$'
                 THEN COALESCE(x.target_id, x.applied)::uuid END)"
        ));
    }
    let mut wh = Vec::new();
    if let Some(id) = f.instruction_id {
        // A mark lists each version of the call, comma-separated (D1175).
        wh.push(format!("r.skill_ref LIKE {}", p.bind(format!("%{id}@%"))));
    }
    if let Some(since) = f.since {
        wh.push(format!("r.final_at >= {}", p.bind(since)));
    }
    if !f.ids.is_empty() {
        wh.push(format!("r.id = ANY({})", p.bind(f.ids.clone())));
    }
    if let Some(hidden) = &hide.objects {
        let ids: Vec<String> = hidden.iter().cloned().collect();
        wh.push(format!("NOT (r.object_id = ANY({}))", p.bind(ids)));
    }
    if let Some(a) = f.author_id {
        wh.push(format!("r.author_id = {}", p.bind(a)));
    }
    let wh = if wh.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", wh.join(" AND "))
    };
    Ok(format!(
        "WITH raw AS ({}),
         r AS (SELECT raw.*, CASE
               WHEN raw.decided_by IS NOT NULL THEN raw.decided_by
               WHEN COALESCE(raw.author_email, '') <> '' THEN
                 (SELECT m.user_id FROM organization_members m JOIN users u ON u.id = m.user_id
                  WHERE m.org_id = {org} AND lower(u.email) = raw.author_email LIMIT 1)
               WHEN raw.final_src LIKE 'manual:%' THEN
                 (SELECT m.user_id FROM organization_members m
                  WHERE m.org_id = {org} AND m.user_id::text = substr(raw.final_src, 8))
               WHEN raw.final_src ~ '^proposal:[0-9a-f-]{{36}}$' THEN
                 (SELECT x.decided_by FROM proposals x
                  WHERE x.org_id = {org} AND x.id = substr(raw.final_src, 10)::uuid)
               END AS author_id
             FROM raw),
         sel AS (SELECT * FROM r {wh})",
        parts.join(" UNION ALL ")
    ))
}

/// Revisions of the org the caller may read, most recent final text first.
pub async fn list(
    db: &DatabaseConnection,
    org_id: i64,
    hide: &Redaction,
    f: &Filter,
    limit: u64,
    offset: u64,
) -> Result<(Vec<Revision>, i64), DbErr> {
    let mut p = Params::default();
    let with = rows_sql(db, org_id, hide, f, &mut p).await?;
    let pg = sea_orm::DatabaseBackend::Postgres;
    let count = db
        .query_one_raw(Statement::from_sql_and_values(
            pg,
            format!("{with} SELECT count(*)::bigint AS n FROM sel"),
            p.0.clone(),
        ))
        .await?
        .and_then(|r| r.try_get::<i64>("", "n").ok())
        .unwrap_or(0);
    let rows = db
        .query_all_raw(Statement::from_sql_and_values(
            pg,
            format!(
                "{with} SELECT id, object_id, type_key, ai_key, final_key, ai_text, final_text,
                   skill_ref, ai_model, ai_at, final_at, author_id
                 FROM sel ORDER BY final_at DESC, id LIMIT {limit} OFFSET {offset}"
            ),
            p.0,
        ))
        .await?;
    let mut out = Vec::new();
    for r in rows {
        let object_id: String = r.try_get("", "object_id")?;
        let (ai_text, final_text): (String, String) =
            (r.try_get("", "ai_text")?, r.try_get("", "final_text")?);
        let diff = revisions::diff(&ai_text, &final_text);
        let wanted = f.instruction_id.map(|id| id.to_string());
        let skill = r
            .try_get::<Option<String>>("", "skill_ref")?
            .and_then(|s| revisions::pick_instruction_ref(&s, wanted.as_deref()));
        let at = |c: &str| -> Result<String, DbErr> {
            Ok(r.try_get::<chrono::DateTime<chrono::FixedOffset>>("", c)?
                .to_rfc3339())
        };
        out.push(Revision {
            id: r.try_get("", "id")?,
            object_id,
            type_key: r.try_get("", "type_key")?,
            ai_key: r.try_get("", "ai_key")?,
            final_key: r.try_get("", "final_key")?,
            distance: revisions::distance(&diff),
            diff,
            ai_text,
            final_text,
            author_id: r.try_get("", "author_id")?,
            instruction_id: skill.as_ref().map(|s| s.0.clone()),
            instruction_number: skill.map(|s| s.1),
            ai_model: r
                .try_get::<Option<String>>("", "ai_model")?
                .filter(|m| !m.is_empty()),
            ai_at: at("ai_at")?,
            final_at: at("final_at")?,
        });
    }
    Ok((out, count))
}

/// Retouche rate of each version of a skill (agents.md D1142): texts it wrote that a
/// declared pair holds, how many got a final text, and how many a person changed.
pub async fn skill_stats(
    db: &DatabaseConnection,
    org_id: i64,
    instruction_id: Uuid,
) -> Result<Vec<InstructionVersionStats>, DbErr> {
    let s = crate::services::ontology::schema(db, org_id)
        .await
        .map_err(|e| DbErr::Custom(e.to_string()))?;
    let mut by: std::collections::BTreeMap<i32, (i64, i64, i64, f64)> = Default::default();
    let prefix = format!("{instruction_id}@");
    for (t, ..) in &s.types {
        for d in &t.properties {
            let Some(ai) = &d.final_of else { continue };
            let rows = db
                .query_all_raw(Statement::from_sql_and_values(
                    sea_orm::DatabaseBackend::Postgres,
                    "SELECT o.property_marks->$3->>'ai_instruction' AS skill_ref,
                       o.properties->>$3 AS ai_text,
                       CASE WHEN NOT (o.property_marks->$4 ? 'ai_model')
                         THEN o.properties->>$4 END AS final_text
                     FROM objects o
                     WHERE o.org_id = $1 AND o.type_key = $2 AND o.valid_to IS NULL
                       AND o.property_marks->$3->>'ai_instruction' LIKE $5",
                    vec![
                        org_id.into(),
                        t.key.clone().into(),
                        ai.clone().into(),
                        d.key.clone().into(),
                        format!("%{prefix}%").into(),
                    ],
                ))
                .await?;
            for r in rows {
                let Some((_, n)) = r.try_get::<Option<String>>("", "skill_ref")?.and_then(|s| {
                    revisions::pick_instruction_ref(&s, Some(&instruction_id.to_string()))
                }) else {
                    continue;
                };
                let e = by.entry(n).or_default();
                e.0 += 1;
                let ai_text: Option<String> = r.try_get("", "ai_text")?;
                let Some(fin) = r
                    .try_get::<Option<String>>("", "final_text")?
                    .filter(|t| !t.is_empty())
                else {
                    continue;
                };
                let dist =
                    revisions::distance(&revisions::diff(&ai_text.unwrap_or_default(), &fin));
                e.1 += 1;
                e.2 += i64::from(dist > 0.0);
                e.3 += dist;
            }
        }
    }
    Ok(by
        .into_iter()
        .map(
            |(number, (uses, revised, changed, dist))| InstructionVersionStats {
                number,
                uses,
                revised,
                changed,
                rate: (revised > 0).then(|| changed as f64 / revised as f64),
                mean_distance: (revised > 0).then_some(dist / revised as f64),
            },
        )
        .collect())
}
