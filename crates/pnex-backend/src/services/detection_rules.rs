//! Detection rules of an org (detection-rules.md D1455, D1460, D1461): YAML documents
//! saved version after version, the Sigma rule inside kept as written.

use pnex_core::detection::{
    wrap, DetectionLevel, DetectionRule, DetectionRuleVersion, DetectionTestResult,
    DetectionViolation, EVENT_MAX_BYTES,
};
use pnex_core::provenance::Provenance;
use pnex_detect::Rule;
use sea_orm::{
    ConnectionTrait, DatabaseBackend, DatabaseConnection, DbErr, QueryResult, Statement,
    TransactionTrait,
};
use serde_json::Value;
use uuid::Uuid;

use crate::services::{rule_turn, stream_detection};

/// Rules of one org: every one published, and as many of its own.
const RULES_MAX: i64 = 10_000;

pub enum DetectionError {
    Invalid(Vec<DetectionViolation>),
    NotFound,
    KeyTaken,
    TooMany,
    /// The rules of the org take their processor: try again.
    Busy,
    VersionConflict {
        expected: i32,
        current: i32,
    },
    Db(DbErr),
}

impl From<DbErr> for DetectionError {
    fn from(e: DbErr) -> Self {
        // Two creations of one key at the same time: the index decides.
        match e.sql_err() {
            Some(sea_orm::SqlErr::UniqueConstraintViolation(m))
                if m.contains("detection_rules_key") =>
            {
                Self::KeyTaken
            }
            _ => Self::Db(e),
        }
    }
}

fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(DatabaseBackend::Postgres, sql, values)
}

const SELECT: &str = "SELECT r.id, r.key, r.name, r.enabled, r.level, r.author, r.source, r.tags, \
    r.current_version_number, v.doc, \
    to_char(r.updated_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"') AS updated_at \
    FROM detection_rules r JOIN detection_rule_versions v \
      ON v.rule_id = r.id AND v.version_number = r.current_version_number";

fn row_rule(r: &QueryResult) -> Result<DetectionRule, DbErr> {
    let level: String = r.try_get("", "level")?;
    Ok(DetectionRule {
        id: r.try_get::<Uuid>("", "id")?.to_string(),
        key: r.try_get("", "key")?,
        name: r.try_get("", "name")?,
        enabled: r.try_get("", "enabled")?,
        level: DetectionLevel::parse(&level).unwrap_or_default(),
        author: r.try_get("", "author")?,
        source: r.try_get("", "source")?,
        tags: r.try_get("", "tags")?,
        current_version_number: r.try_get("", "current_version_number")?,
        document: r.try_get("", "doc")?,
        updated_at: r.try_get("", "updated_at")?,
    })
}

#[derive(Default)]
pub struct Filter {
    /// In the title, the key or the source.
    pub search: String,
    pub level: Option<DetectionLevel>,
    pub enabled: Option<bool>,
    /// Only these, when a label is asked.
    pub only: Option<Vec<Uuid>>,
}

/// One page of the rules, by title, and how many there are.
pub async fn list(
    db: &DatabaseConnection,
    org_id: i64,
    f: &Filter,
    limit: i64,
    offset: i64,
) -> Result<(i64, Vec<DetectionRule>), DetectionError> {
    const WHERE: &str = " WHERE r.org_id = $1 \
        AND ($2 = '' OR position(lower($2) IN lower(r.name || ' ' || r.key || ' ' || r.source)) > 0) \
        AND ($3::text IS NULL OR r.level = $3) AND ($4::boolean IS NULL OR r.enabled = $4) \
        AND ($5::uuid[] IS NULL OR r.id = ANY($5))";
    let only = f.only.clone();
    let mut values: Vec<sea_orm::Value> = vec![
        org_id.into(),
        f.search.trim().into(),
        f.level.map(|l| l.as_str().to_string()).into(),
        f.enabled.into(),
        only.into(),
    ];
    let count = format!("SELECT count(*) AS n FROM detection_rules r{WHERE}");
    let count: i64 = db
        .query_one_raw(stmt(&count, values.clone()))
        .await?
        .map_or(Ok(0), |r| r.try_get("", "n"))?;
    values.extend([limit.into(), offset.into()]);
    let sql = format!("{SELECT}{WHERE} ORDER BY lower(r.name), r.id LIMIT $6 OFFSET $7");
    let rows = db.query_all_raw(stmt(&sql, values)).await?;
    Ok((count, rows.iter().map(row_rule).collect::<Result<_, _>>()?))
}

/// `id`: a UUID, or the key.
pub async fn get(
    db: &DatabaseConnection,
    org_id: i64,
    id: &str,
) -> Result<DetectionRule, DetectionError> {
    let sql = format!("{SELECT} WHERE r.org_id = $1 AND (r.key = $2 OR r.id::text = $2)");
    let row = db
        .query_one_raw(stmt(&sql, vec![org_id.into(), id.into()]))
        .await?
        .ok_or(DetectionError::NotFound)?;
    Ok(row_rule(&row)?)
}

/// The document read whole, away from the threads that answer requests: a rule may hold
/// thousands of patterns.
async fn read(org_id: i64, text: String) -> Result<Rule, DetectionError> {
    rule_turn::run(org_id, move || Rule::read(&text))
        .await
        .ok_or(DetectionError::Busy)?
        .map_err(DetectionError::Invalid)
}

/// A rule on one event. Neither is kept.
pub async fn test(
    org_id: i64,
    text: String,
    event: Value,
) -> Result<DetectionTestResult, DetectionError> {
    if event.to_string().len() > EVENT_MAX_BYTES {
        let v = DetectionViolation::new("event", format!("max_bytes:{EVENT_MAX_BYTES}"));
        return Err(DetectionError::Invalid(vec![v]));
    }
    let work = move || Rule::read(&wrap(&text).unwrap_or(text))?.test(&event);
    rule_turn::run(org_id, work)
        .await
        .ok_or(DetectionError::Busy)?
        .map_err(DetectionError::Invalid)
}

/// What a list shows, out of the rule itself.
fn columns(rule: &Rule) -> Vec<sea_orm::Value> {
    let s = &rule.sigma;
    vec![
        s.title.trim().into(),
        rule.doc.spec.enabled.into(),
        rule.level().as_str().into(),
        s.author.as_deref().unwrap_or_default().into(),
        rule.source().into(),
        s.tags.clone().into(),
    ]
}

async fn add_version<C: ConnectionTrait>(
    db: &C,
    id: Uuid,
    number: i32,
    text: &str,
    prov: &Provenance,
) -> Result<(), DbErr> {
    let mut values = vec![id.into(), number.into(), text.into()];
    values.extend(crate::services::provenance::values(prov));
    let sql = format!(
        "INSERT INTO detection_rule_versions (rule_id, version_number, doc, {}) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        crate::services::provenance::COLUMNS
    );
    db.execute_raw(stmt(&sql, values)).await?;
    Ok(())
}

/// `text`: a manifest, or a Sigma rule alone, then wrapped and off.
pub async fn create(
    db: &DatabaseConnection,
    org_id: i64,
    prov: &Provenance,
    text: &str,
    may_enable: bool,
) -> Result<DetectionRule, DetectionError> {
    let text = wrap(text).unwrap_or_else(|| text.to_string());
    let rule = read(org_id, text.clone()).await?;
    only_a_person(rule.doc.spec.enabled, may_enable)?;
    let count = db
        .query_one_raw(stmt(
            "SELECT count(*) AS n FROM detection_rules WHERE org_id = $1",
            vec![org_id.into()],
        ))
        .await?
        .map_or(Ok(0), |r| r.try_get::<i64>("", "n"))?;
    if count >= RULES_MAX {
        return Err(DetectionError::TooMany);
    }
    let id = Uuid::new_v4();
    let mut values = vec![
        id.into(),
        org_id.into(),
        rule.doc.metadata.name.clone().into(),
    ];
    values.extend(columns(&rule));
    let txn = db.begin().await?;
    txn.execute_raw(stmt(
        "INSERT INTO detection_rules (id, org_id, key, name, enabled, level, author, source, tags) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
        values,
    ))
    .await?;
    add_version(&txn, id, 1, &text, prov).await?;
    fits(&txn, org_id, &rule).await?;
    txn.commit().await?;
    get(db, org_id, &id.to_string()).await
}

/// A machine writes a draft; a person turns the rule on (D563). It does not change a rule
/// that runs either.
fn only_a_person(enabled: bool, may_enable: bool) -> Result<(), DetectionError> {
    if enabled && !may_enable {
        let v = DetectionViolation::new("spec.enabled", "person_only");
        return Err(DetectionError::Invalid(vec![v]));
    }
    Ok(())
}

/// Saves the next version, on the one that was read.
pub async fn update(
    db: &DatabaseConnection,
    org_id: i64,
    prov: &Provenance,
    id: Uuid,
    expected: i32,
    text: &str,
    may_enable: bool,
) -> Result<DetectionRule, DetectionError> {
    let rule = read(org_id, text.to_string()).await?;
    let txn = db.begin().await?;
    let row = txn
        .query_one_raw(stmt(
            "SELECT key, enabled, current_version_number FROM detection_rules \
             WHERE org_id = $1 AND id = $2 FOR UPDATE",
            vec![org_id.into(), id.into()],
        ))
        .await?
        .ok_or(DetectionError::NotFound)?;
    let current: i32 = row.try_get("", "current_version_number")?;
    if current != expected {
        return Err(DetectionError::VersionConflict { expected, current });
    }
    let enabled = rule.doc.spec.enabled || row.try_get::<bool>("", "enabled")?;
    only_a_person(enabled, may_enable)?;
    if row.try_get::<String>("", "key")? != rule.doc.metadata.name {
        let v = DetectionViolation::new("metadata.name", "immutable");
        return Err(DetectionError::Invalid(vec![v]));
    }
    add_version(&txn, id, current + 1, text, prov).await?;
    let mut values = vec![id.into(), (current + 1).into()];
    values.extend(columns(&rule));
    txn.execute_raw(stmt(
        "UPDATE detection_rules SET current_version_number = $2, name = $3, enabled = $4, \
         level = $5, author = $6, source = $7, tags = $8, updated_at = now() WHERE id = $1",
        values,
    ))
    .await?;
    fits(&txn, org_id, &rule).await?;
    txn.commit().await?;
    get(db, org_id, &id.to_string()).await
}

/// Every server and outpost loads the rules that are on together.
async fn fits(db: &impl ConnectionTrait, org_id: i64, rule: &Rule) -> Result<(), DetectionError> {
    if rule.doc.spec.enabled && stream_detection::too_large(db, org_id).await? {
        return Err(DetectionError::TooMany);
    }
    Ok(())
}

pub async fn delete(db: &DatabaseConnection, org_id: i64, id: Uuid) -> Result<(), DetectionError> {
    let done = db
        .execute_raw(stmt(
            "DELETE FROM detection_rules WHERE org_id = $1 AND id = $2",
            vec![org_id.into(), id.into()],
        ))
        .await?;
    match done.rows_affected() {
        0 => Err(DetectionError::NotFound),
        _ => Ok(()),
    }
}

fn version_select() -> String {
    format!(
        "SELECT version_number, doc, {}, \
         to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"') AS created_at \
         FROM detection_rule_versions WHERE rule_id = $1",
        crate::services::provenance::COLUMNS
    )
}

fn version_of(r: &QueryResult) -> Result<DetectionRuleVersion, DbErr> {
    Ok(DetectionRuleVersion {
        version_number: r.try_get("", "version_number")?,
        document: r.try_get("", "doc")?,
        provenance: crate::services::provenance::from_row(r)?,
        created_at: r.try_get("", "created_at")?,
    })
}

/// The versions of a rule, the latest first, and their count.
pub async fn versions(
    db: &DatabaseConnection,
    org_id: i64,
    id: Uuid,
    limit: i64,
    offset: i64,
) -> Result<(i64, Vec<DetectionRuleVersion>), DetectionError> {
    let latest = get(db, org_id, &id.to_string()).await?;
    let sql = format!(
        "{} ORDER BY version_number DESC LIMIT $2 OFFSET $3",
        version_select()
    );
    let rows = db
        .query_all_raw(stmt(&sql, vec![id.into(), limit.into(), offset.into()]))
        .await?;
    let rows = rows.iter().map(version_of).collect::<Result<_, _>>()?;
    // Versions are never deleted alone: the latest number is their count.
    Ok((latest.current_version_number.into(), rows))
}

pub async fn version(
    db: &DatabaseConnection,
    org_id: i64,
    id: Uuid,
    number: i32,
) -> Result<DetectionRuleVersion, DetectionError> {
    get(db, org_id, &id.to_string()).await?;
    let sql = format!("{} AND version_number = $2", version_select());
    let row = db
        .query_one_raw(stmt(&sql, vec![id.into(), number.into()]))
        .await?
        .ok_or(DetectionError::NotFound)?;
    Ok(version_of(&row)?)
}
