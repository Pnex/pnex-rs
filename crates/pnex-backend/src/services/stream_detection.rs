//! The detection rules of an org on its streams (detection-rules.md D1453, D1472): which
//! ones run on each, and what they find, written once per step to the Table a person chose.
//! A finding names the rule, the entity and a count. The event stays where it passed.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use arrow_array::{ArrayRef, Int64Array, RecordBatch, StringArray, TimestampMicrosecondArray};
use arrow_schema::{DataType, Field, Schema, TimeUnit};
use pnex_core::detection::{
    DetectionFinding, DetectionLevel, DetectionSource, RunningRule, StreamDetection,
    FIELD_MAX_BYTES,
};
use pnex_core::outposts::OutpostRules;
use pnex_detect::atr::{PRODUCT, SERVICE};
use pnex_detect::stream::RuleSet;
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseConnection, DbErr, Statement};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::services::datasets::{self, DatasetError};
use crate::services::ontology::cases::rules::{propose_rules, FiredOn, FiredRule, FiredStream};
use crate::services::ontology::OntologyError;
use crate::services::rule_turn;

/// Rule sets a replica keeps ready for its webhooks: all the public Windows rules take
/// 130 MB.
const READY_MAX: usize = 8;

fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(DatabaseBackend::Postgres, sql, values)
}

/// The Table named in the settings of a stream, which a person may load.
pub async fn table_of(
    db: &impl ConnectionTrait,
    org_id: i64,
    d: &StreamDetection,
) -> Result<Option<Uuid>, DbErr> {
    db.query_one_raw(stmt(
        "SELECT id FROM datasets WHERE org_id = $1 AND name = $2 AND import_id IS NULL",
        vec![org_id.into(), d.table.as_str().into()],
    ))
    .await?
    .map(|r| r.try_get("", "id"))
    .transpose()
}

/// Puts rules on the stream `which` finds, or takes them off.
pub async fn set(
    db: &impl ConnectionTrait,
    which: &str,
    owner: Uuid,
    name: &str,
    d: Option<&StreamDetection>,
    table: Option<Uuid>,
) -> Result<(), DbErr> {
    db.execute_raw(stmt(
        &format!(
            "UPDATE series_subscriptions SET detection = $3, findings_dataset_id = $4, \
               unseen = '[]', unseen_for = NULL, error = NULL WHERE {which}"
        ),
        vec![
            owner.into(),
            name.into(),
            d.map(|d| json!(d)).into(),
            table.into(),
        ],
    ))
    .await
    .map(drop)
}

/// Bytes of the documents of the rules that are on: every one published takes 12 MB.
const ON_MAX_BYTES: i64 = 32 * 1024 * 1024;

/// Whether the rules that are on are too large together.
pub async fn too_large(db: &impl ConnectionTrait, org_id: i64) -> Result<bool, DbErr> {
    db.query_one_raw(stmt(
        "SELECT coalesce(sum(octet_length(v.doc)), 0) > $2 AS v FROM detection_rules r \
         JOIN detection_rule_versions v \
           ON v.rule_id = r.id AND v.version_number = r.current_version_number \
         WHERE r.org_id = $1 AND r.enabled",
        vec![org_id.into(), ON_MAX_BYTES.into()],
    ))
    .await?
    .map_or(Ok(false), |r| r.try_get("", "v"))
}

/// The day exceptions are compared with, in UTC.
pub fn today() -> String {
    chrono::Utc::now().format("%Y-%m-%d").to_string()
}

/// The agents of the server read the rules written for them alone (D1477): an org may have
/// thousands on for its machines. Any other stream reads what it may carry.
fn only(source: &DetectionSource) -> Option<String> {
    (source.product.as_deref() == Some(PRODUCT) && source.service.as_deref() == Some(SERVICE))
        .then(|| format!("{PRODUCT} / {SERVICE}"))
}

/// Whether the org watches its agents: most do not, and take no place among the sets ready.
pub async fn watches_agents(db: &DatabaseConnection, org_id: i64) -> Result<bool, DbErr> {
    let on = db
        .query_one_raw(stmt(
            "SELECT 1 AS one FROM detection_rules \
             WHERE org_id = $1 AND enabled AND lower(source) = $2 LIMIT 1",
            vec![org_id.into(), format!("{PRODUCT} / {SERVICE}").into()],
        ))
        .await?;
    Ok(on.is_some())
}

/// What names the rules that are on and the stream they run on: any change gives another,
/// and so does the end of an exception.
async fn digest(
    db: &DatabaseConnection,
    org_id: i64,
    d: &StreamDetection,
) -> Result<String, DbErr> {
    let on: String = db
        .query_one_raw(stmt(
            "SELECT coalesce(string_agg(id || '@' || current_version_number || ':' || \
               (SELECT count(*) FROM unnest(exception_ends) e \
                WHERE e < (now() AT TIME ZONE 'UTC')::date), ',' ORDER BY id), '') AS v \
             FROM detection_rules WHERE org_id = $1 AND enabled \
               AND ($2::text IS NULL OR lower(source) = $2)",
            vec![org_id.into(), only(&d.source).into()],
        ))
        .await?
        .map_or(Ok(String::new()), |r| r.try_get("", "v"))?;
    Ok(hex::encode(Sha256::digest(
        json!([d.source, on]).to_string(),
    )))
}

/// The rules of a stream, unless `known` still names them.
pub async fn rules(
    db: &DatabaseConnection,
    org_id: i64,
    detection: Option<&StreamDetection>,
    known: Option<&str>,
) -> Result<Option<OutpostRules>, DbErr> {
    let Some(d) = detection else {
        let none = OutpostRules::default();
        return Ok((known != Some(none.digest.as_str())).then_some(none));
    };
    let digest = digest(db, org_id, d).await?;
    if known == Some(digest.as_str()) {
        return Ok(None);
    }
    // Two rules saved at the same moment may pass the limit together.
    if too_large(db, org_id).await? {
        return Err(DbErr::Custom("too many bytes of detection rules".into()));
    }
    let rows = db
        .query_all_raw(stmt(
            "SELECT r.id, r.current_version_number, v.doc FROM detection_rules r \
             JOIN detection_rule_versions v \
               ON v.rule_id = r.id AND v.version_number = r.current_version_number \
             WHERE r.org_id = $1 AND r.enabled \
               AND ($2::text IS NULL OR lower(r.source) = $2) ORDER BY r.id",
            vec![org_id.into(), only(&d.source).into()],
        ))
        .await?;
    let rules = rows.iter().map(|r| {
        Ok(RunningRule {
            id: r.try_get::<Uuid>("", "id")?.to_string(),
            version: r.try_get("", "current_version_number")?,
            document: r.try_get("", "doc")?,
        })
    });
    Ok(Some(OutpostRules {
        digest,
        today: today(),
        source: d.source.clone(),
        rules: rules.collect::<Result<_, DbErr>>()?,
        chains: None,
    }))
}

/// States of the chains kept for one stream: a stream that starts again takes the last one
/// at or before its position.
// shortcut: a stop in the middle of a catch-up longer than this many steps starts its chains
// empty; keep more, or by time, if a client sees it.
const CHAIN_STATES_KEPT: i64 = 100;

/// Keeps the state of the chains of a stream at the end of a step (D1463). A webhook keeps
/// one state, which each call `replace`s.
pub async fn keep_chains(
    db: &impl ConnectionTrait,
    stream: Uuid,
    before: i64,
    state: &Value,
    replace: bool,
) -> Result<(), DbErr> {
    let then = if replace {
        "DO UPDATE SET state = excluded.state"
    } else {
        "DO NOTHING"
    };
    db.execute_raw(stmt(
        &format!(
            "INSERT INTO detection_chain_states (subscription_id, before, state) \
             VALUES ($1, $2, $3) ON CONFLICT (subscription_id, before) {then}"
        ),
        vec![stream.into(), before.into(), state.clone().into()],
    ))
    .await?;
    db.execute_raw(stmt(
        "DELETE FROM detection_chain_states WHERE subscription_id = $1 AND before < \
           (SELECT before FROM detection_chain_states WHERE subscription_id = $1 \
            ORDER BY before DESC OFFSET $2 LIMIT 1)",
        vec![stream.into(), (CHAIN_STATES_KEPT - 1).into()],
    ))
    .await
    .map(drop)
}

/// The state of the chains of a stream at `before`: the last one kept at or before it.
pub async fn chains_at(
    db: &impl ConnectionTrait,
    stream: Uuid,
    before: i64,
) -> Result<Option<Value>, DbErr> {
    let row = db
        .query_one_raw(stmt(
            "SELECT state FROM detection_chain_states WHERE subscription_id = $1 \
               AND before <= $2 ORDER BY before DESC LIMIT 1",
            vec![stream.into(), before.into()],
        ))
        .await?;
    row.map(|r| r.try_get("", "state")).transpose()
}

/// A rule set ready to run, and the digest of its rules.
pub type Ready = (String, Arc<RuleSet>);

/// The rules of a webhook, ready: read again only when one changed. Many calls at once
/// prepare them once, and hold no other webhook. `None`: the rules of the org are busy.
pub async fn ready(
    db: &DatabaseConnection,
    org_id: i64,
    stream: Uuid,
    d: &StreamDetection,
) -> Result<Option<Ready>, DbErr> {
    type One = Arc<tokio::sync::Mutex<Option<Ready>>>;
    static ALL: LazyLock<Mutex<HashMap<(i64, Uuid), One>>> = LazyLock::new(Default::default);
    let key = (org_id, stream);
    let one = {
        let mut all = ALL.lock().unwrap_or_else(PoisonError::into_inner);
        if all.len() >= READY_MAX && !all.contains_key(&key) {
            // An org with many webhooks takes the place of its own first.
            let mut held = all.keys().copied();
            let other = held.clone().find(|k| k.0 == org_id).or_else(|| held.next());
            other.map(|k| all.remove(&k));
        }
        all.entry(key).or_default().clone()
    };
    let mut one = one.lock_owned().await;
    let known = one.as_ref().map(|(digest, _)| digest.as_str());
    let given = match (rules(db, org_id, Some(d), known).await?, &*one) {
        (None, Some(ready)) => return Ok(Some(ready.clone())),
        (given, _) => given.unwrap_or_default(),
    };
    // Goes on when the caller hangs up: the next call finds them ready.
    let prepared = tokio::spawn(async move {
        let digest = given.digest.clone();
        let read = move || RuleSet::new(&given.source, &given.rules, &given.today);
        let Some(read) = rule_turn::run(org_id, read).await else {
            return Ok(None);
        };
        let (set, refused) =
            read.map_err(|v| DbErr::Custom(format!("rules: {} {}", v.path, v.code)))?;
        if !refused.is_empty() {
            let ids: Vec<&str> = refused.iter().map(|(id, _)| id.as_str()).collect();
            tracing::warn!(org_id, rules = ?ids, "detection rules that cannot run on a webhook");
        }
        let ready = (digest, Arc::new(set));
        *one = Some(ready.clone());
        Ok(Some(ready))
    });
    prepared
        .await
        .map_err(|e| DbErr::Custom(format!("the reader of rules stopped: {e}")))?
}

/// Keeps the fields no event carried. With the digest of the rules, only those told before
/// that are still missing: each call of a webhook sees a few events.
pub async fn unseen(
    db: &impl ConnectionTrait,
    stream: Uuid,
    digest: Option<&str>,
    fields: &[String],
) -> Result<(), DbErr> {
    // A hint only: a name the database would refuse is left out.
    let fit = |f: &&String| f.len() <= FIELD_MAX_BYTES && !f.contains('\0');
    let fields: Vec<&String> = fields.iter().filter(fit).collect();
    db.execute_raw(stmt(
        "UPDATE series_subscriptions SET unseen_for = $2, unseen = CASE \
           WHEN $2::text IS NULL OR unseen_for IS DISTINCT FROM $2 \
             THEN jsonb_path_query_array($3, '$[0 to 199]') \
           ELSE (SELECT coalesce(jsonb_agg(f ORDER BY f), '[]') FROM jsonb_array_elements(unseen) f \
                 WHERE $3 @> f) END \
         WHERE id = $1 AND ($2::text IS NULL OR unseen_for IS DISTINCT FROM $2 \
           OR EXISTS (SELECT 1 FROM jsonb_array_elements(unseen) f WHERE NOT $3 @> f))",
        vec![
            stream.into(),
            digest.map(str::to_string).into(),
            json!(fields).into(),
        ],
    ))
    .await?;
    Ok(())
}

/// Where findings are written.
pub struct Found<'a> {
    pub stream: &'a str,
    pub environment: &'a str,
    pub by: &'a [String],
    /// The identifier of the entity of each finding, as in the series.
    pub series: &'a [String],
    pub at: i64,
}

/// What is told of a rule beside what it found.
pub struct FoundRule {
    pub key: String,
    pub name: String,
    pub level: String,
    pub author: String,
}

/// The rules of the findings, by id. One deleted since is absent.
pub async fn found_rules(
    db: &DatabaseConnection,
    org_id: i64,
    findings: &[DetectionFinding],
) -> Result<HashMap<String, FoundRule>, DbErr> {
    let ids: Vec<Uuid> = findings
        .iter()
        .filter_map(|f| Uuid::parse_str(&f.rule).ok())
        .collect();
    let rows = db
        .query_all_raw(stmt(
            "SELECT id, key, name, level, author FROM detection_rules \
             WHERE org_id = $1 AND id = ANY($2)",
            vec![org_id.into(), ids.into()],
        ))
        .await?;
    let read = rows.iter().map(|r| {
        let rule = FoundRule {
            key: r.try_get("", "key")?,
            name: r.try_get("", "name")?,
            level: r.try_get("", "level")?,
            author: r.try_get("", "author")?,
        };
        Ok((r.try_get::<Uuid>("", "id")?.to_string(), rule))
    });
    read.collect()
}

/// Asks a person about the findings the stream wants in a case (D1458), one entity at a time.
pub async fn propose(
    db: &DatabaseConnection,
    org_id: i64,
    stream: Uuid,
    of: &Found<'_>,
    d: &StreamDetection,
    findings: &[DetectionFinding],
    rules: &HashMap<String, FoundRule>,
) -> Result<(), DbErr> {
    let Some(from) = d.cases.from else {
        return Ok(());
    };
    let mut by_entity: HashMap<&[String], Vec<FiredRule>> = HashMap::new();
    for f in findings {
        let Some(rule) = rules.get(&f.rule) else {
            continue;
        };
        let level = DetectionLevel::parse(&rule.level).unwrap_or_default();
        if level < from {
            continue;
        }
        by_entity.entry(&f.entity).or_default().push(FiredRule {
            id: f.rule.clone(),
            title: rule.name.clone(),
            level,
            author: rule.author.clone(),
            count: f.count,
        });
    }
    let fired = by_entity
        .into_iter()
        .map(|(entity, rules)| FiredOn {
            entity: entity.to_vec(),
            rules,
        })
        .collect();
    let stream = FiredStream {
        id: stream,
        name: of.stream,
        environment: of.environment,
        by: of.by,
        at: of.at,
        cases: &d.cases,
    };
    match propose_rules(db, org_id, &stream, fired).await {
        Ok(()) => Ok(()),
        Err(OntologyError::Db(e)) => Err(e),
        // The Table still gets its rows: a refusal would come back with each try.
        Err(e) => {
            tracing::warn!(org_id, stream = %stream.id, error = ?e, "findings not proposed");
            Ok(())
        }
    }
}

/// The findings of a step as the rows of a Table: every stream of an org may share one.
pub fn batch(
    of: &Found<'_>,
    findings: &[DetectionFinding],
    known: &HashMap<String, FoundRule>,
) -> Result<RecordBatch, DatasetError> {
    let n = findings.len();
    // A rule deleted since keeps its id: what it found is told all the same.
    let about = |of: fn(&FoundRule) -> &String| -> ArrayRef {
        let of = |f: &DetectionFinding| known.get(&f.rule).map(of);
        Arc::new(findings.iter().map(of).collect::<StringArray>())
    };
    let keys = findings
        .iter()
        .map(|f| Some(known.get(&f.rule).map_or(&f.rule, |r| &r.key)));
    let text = |v: &str| -> ArrayRef { Arc::new(StringArray::from(vec![v.to_string(); n])) };
    let entity = findings.iter().map(|f| {
        let parts: serde_json::Map<_, _> = of
            .by
            .iter()
            .cloned()
            .zip(f.entity.iter().map(|e| json!(e)))
            .collect();
        Some(serde_json::Value::Object(parts).to_string())
    });
    let number = |v: Vec<i64>| -> ArrayRef { Arc::new(Int64Array::from(v)) };
    let at = TimestampMicrosecondArray::from(vec![of.at * 1_000_000; n]).with_timezone("+00:00");
    let columns: Vec<(&str, ArrayRef)> = vec![
        ("at", Arc::new(at)),
        ("series", Arc::new(StringArray::from(of.series.to_vec()))),
        ("entity", Arc::new(entity.collect::<StringArray>())),
        ("rule", Arc::new(keys.collect::<StringArray>())),
        ("title", about(|r| &r.name)),
        ("level", about(|r| &r.level)),
        ("author", about(|r| &r.author)),
        (
            "rule_version",
            number(findings.iter().map(|f| f.version.into()).collect()),
        ),
        ("count", number(findings.iter().map(|f| f.count).collect())),
        ("stream", text(of.stream)),
        ("environment", text(of.environment)),
    ];
    let when = DataType::Timestamp(TimeUnit::Microsecond, Some("+00:00".into()));
    let fields: Vec<Field> = columns
        .iter()
        .map(|(name, c)| match *name {
            "at" => Field::new(*name, when.clone(), true),
            _ => Field::new(*name, c.data_type().clone(), true),
        })
        .collect();
    let columns = columns.into_iter().map(|(_, c)| c).collect();
    RecordBatch::try_new(Arc::new(Schema::new(fields)), columns)
        .map_err(|e| DatasetError::Storage(e.to_string()))
}

/// Writes them. Sent twice, they are kept once.
pub async fn write(
    db: &DatabaseConnection,
    store: &crate::services::artifact_store::S3Store,
    org_id: i64,
    table: Uuid,
    rows: &RecordBatch,
    step: (Uuid, i64, i64),
) -> Result<(), DatasetError> {
    let read = datasets::Read {
        found_step: Some(step),
        ..Default::default()
    };
    datasets::append_read(db, store, org_id, table, rows, read)
        .await
        .map(drop)
}
