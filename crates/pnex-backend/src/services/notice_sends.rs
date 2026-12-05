//! Notices sent outside the app (proposals.md D1063). Each one is a durable row of
//! `notice_sends`, claimed and retried by the sweep:
//! - a member's e-mail, through the org's notice channel, else the system mail; the
//!   member may turn it off on their profile;
//! - a team's message, on the team's shared channel.
//!
//! The text is the org's template for the notice kind, else the default of the code
//! (`notice-templates.json`), in the member's language. Every attempt is journaled.

use std::collections::BTreeMap;
use std::time::Duration;

use loco_rs::app::AppContext;
use pnex_core::{NotifyDeliveryEntry, DELIVERY_FAILED, DELIVERY_SENT};
use sea_orm::{ConnectionTrait, DatabaseBackend, DbErr, QueryResult, Statement};
use serde_json::{Map, Value};
use uuid::Uuid;

use super::secrets::Keyring;

/// Tries per send before it is `failed`.
const MAX_ATTEMPTS: i16 = 5;
/// Sends claimed per sweep tick.
const BATCH: i64 = 50;
/// Defaults by kind, then language: `{subject, body}`.
const DEFAULTS: &str = include_str!("../../notice-templates.json");

fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(DatabaseBackend::Postgres, sql, values)
}

/// The notice kinds that have a template.
pub fn purposes() -> Vec<String> {
    defaults().keys().cloned().collect()
}

fn defaults() -> Map<String, Value> {
    serde_json::from_str(DEFAULTS).expect("notice-templates.json")
}

/// The default `(subject, body)` of a kind in `lang` (`en` when missing).
pub fn default_template(kind: &str, lang: &str) -> Option<(String, String)> {
    let all = defaults();
    let by_lang = all.get(kind)?;
    let t = by_lang.get(lang).or_else(|| by_lang.get("en"))?;
    Some((
        t["subject"].as_str()?.to_string(),
        t["body"].as_str()?.to_string(),
    ))
}

/// Queues the e-mail of each of `users` who keeps it on, and the message of `team` when
/// it has a shared channel.
#[allow(clippy::too_many_arguments)]
pub async fn enqueue<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    users: &[i64],
    team: Option<Uuid>,
    kind: &str,
    args: &Map<String, Value>,
    link: Option<&str>,
    subject: Option<&str>,
) -> Result<(), DbErr> {
    let args = Value::Object(args.clone());
    db.execute_raw(stmt(
        "INSERT INTO notice_sends (org_id, user_id, kind, args, link, subject) \
         SELECT $1, u.id, $3, $4, $5, $6 FROM users u \
         LEFT JOIN user_profiles p ON p.user_id = u.id \
         WHERE u.id = ANY($2) AND coalesce(p.notice_email, true)",
        vec![
            org_id.into(),
            users.to_vec().into(),
            kind.into(),
            args.clone().into(),
            link.map(str::to_string).into(),
            subject.map(str::to_string).into(),
        ],
    ))
    .await?;
    if let Some(team) = team {
        db.execute_raw(stmt(
            "INSERT INTO notice_sends (org_id, team_id, kind, args, link, subject) \
             SELECT $1, t.id, $3, $4, $5, $6 FROM iam_teams t \
             WHERE t.org_id = $1 AND t.id = $2 AND t.channel_id IS NOT NULL",
            vec![
                org_id.into(),
                team.into(),
                kind.into(),
                args.into(),
                link.map(str::to_string).into(),
                subject.map(str::to_string).into(),
            ],
        ))
        .await?;
    }
    Ok(())
}

/// Where a claimed send goes, resolved at send time.
struct Target {
    /// `None` = the system mail.
    channel: Option<(Uuid, String, Value)>,
    /// The member's address (e-mail sends).
    to: Option<String>,
    lang: String,
}

/// What a send ended as.
enum Outcome {
    Sent(Option<Uuid>, String),
    /// Nothing to send to: no address, turned off, no channel.
    Off(&'static str),
    Failed(Option<Uuid>, String, String),
}

async fn target<C: ConnectionTrait>(db: &C, row: &QueryResult) -> Result<Option<Target>, DbErr> {
    let org_id: i64 = row.try_get("", "org_id")?;
    if let Some(team) = row.try_get::<Option<Uuid>>("", "team_id")? {
        let ch = db
            .query_one_raw(stmt(
                "SELECT c.id, c.kind, c.config FROM iam_teams t \
                 JOIN notify_channels c ON c.id = t.channel_id AND c.org_id = t.org_id \
                 WHERE t.id = $1 AND t.org_id = $2 AND c.enabled",
                vec![team.into(), org_id.into()],
            ))
            .await?;
        return Ok(ch.map(|c| Target {
            channel: Some((
                c.try_get("", "id").unwrap_or_default(),
                c.try_get("", "kind").unwrap_or_default(),
                c.try_get("", "config").unwrap_or_default(),
            )),
            to: None,
            lang: "en".into(),
        }));
    }
    let user: i64 = row.try_get("", "user_id")?;
    let Some(u) = db
        .query_one_raw(stmt(
            "SELECT u.email, coalesce(p.language, 'en') AS lang, \
               coalesce(p.notice_email, true) AS on_, \
               c.id AS channel_id, c.kind, c.config \
             FROM users u \
             LEFT JOIN user_profiles p ON p.user_id = u.id \
             LEFT JOIN organizations o ON o.id = $2 \
             LEFT JOIN notify_channels c ON c.id = o.notice_channel_id AND c.org_id = o.id \
               AND c.enabled AND c.kind = 'smtp' \
             WHERE u.id = $1",
            vec![user.into(), org_id.into()],
        ))
        .await?
    else {
        return Ok(None);
    };
    let email: String = u.try_get("", "email")?;
    if !u.try_get::<bool>("", "on_")? || email.trim().is_empty() {
        return Ok(None);
    }
    let channel = match u.try_get::<Option<Uuid>>("", "channel_id")? {
        Some(id) => Some((id, u.try_get("", "kind")?, u.try_get("", "config")?)),
        None => None,
    };
    Ok(Some(Target {
        channel,
        to: Some(email),
        lang: u.try_get("", "lang")?,
    }))
}

/// The rendered message: the org's template for the kind, else the default.
async fn message<C: ConnectionTrait>(
    db: &C,
    row: &QueryResult,
    lang: &str,
) -> Result<pnex_notify::Message, String> {
    let org_id: i64 = row.try_get("", "org_id").map_err(|e| e.to_string())?;
    let kind: String = row.try_get("", "kind").map_err(|e| e.to_string())?;
    let stored = db
        .query_one_raw(stmt(
            "SELECT t.subject, t.body, o.name FROM organizations o \
             LEFT JOIN notify_templates t ON t.org_id = o.id AND t.purpose = $2 \
             WHERE o.id = $1",
            vec![org_id.into(), kind.clone().into()],
        ))
        .await
        .map_err(|e| e.to_string())?
        .ok_or("organization not found")?;
    let org: String = stored.try_get("", "name").unwrap_or_default();
    let (subject, body) = match stored.try_get::<Option<String>>("", "body").ok().flatten() {
        Some(body) => (
            stored
                .try_get::<Option<String>>("", "subject")
                .ok()
                .flatten(),
            body,
        ),
        None => {
            let (s, b) = default_template(&kind, lang).ok_or("no template for this notice")?;
            (Some(s), b)
        }
    };
    let mut ctx: Map<String, Value> = row
        .try_get::<Value>("", "args")
        .ok()
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();
    ctx.insert("org".into(), org.into());
    let link = row
        .try_get::<Option<String>>("", "link")
        .ok()
        .flatten()
        .unwrap_or_default();
    let link = match crate::app::prod_host() {
        Some(host) => format!("https://{host}{link}"),
        None => link,
    };
    ctx.insert("link".into(), link.into());
    let due = ctx
        .get("due_at")
        .and_then(Value::as_str)
        .and_then(|d| chrono::DateTime::parse_from_rfc3339(d).ok())
        .map(|d| {
            d.with_timezone(&chrono::Utc)
                .format("%Y-%m-%d %H:%M UTC")
                .to_string()
        });
    ctx.insert("due".into(), due.map(Value::from).unwrap_or(Value::Null));
    pnex_notify::render(
        subject.as_deref(),
        &body,
        &BTreeMap::new(),
        Value::Object(ctx),
        Value::Null,
    )
    .map_err(|e| e.to_string())
}

async fn send_one<C: ConnectionTrait>(db: &C, ring: &Keyring, row: &QueryResult) -> Outcome {
    let target = match target(db, row).await {
        Ok(Some(t)) => t,
        Ok(None) => return Outcome::Off("no recipient or channel"),
        Err(e) => return Outcome::Failed(None, String::new(), e.to_string()),
    };
    let msg = match message(db, row, &target.lang).await {
        Ok(m) => m,
        Err(e) => return Outcome::Failed(None, String::new(), e),
    };
    let Some((id, kind, config)) = target.channel else {
        // The system mail.
        let to = target.to.unwrap_or_default();
        return match super::system_mail::send(db, ring, &to, &msg).await {
            Ok(true) => Outcome::Sent(None, "smtp".into()),
            Ok(false) => Outcome::Off("system mail not configured"),
            Err(e) => Outcome::Failed(None, "smtp".into(), e),
        };
    };
    let org_id: i64 = row.try_get("", "org_id").unwrap_or_default();
    let sent = async {
        let mut config = super::secrets::notify::sendable(db, ring, Some(org_id), &kind, &config)
            .await
            .map_err(|e| e.to_string())?;
        if let (Some(to), Some(c)) = (&target.to, config.as_object_mut()) {
            c.insert("to".into(), to.clone().into());
        }
        let ch = pnex_notify::channel(&kind).ok_or("unknown channel kind")?;
        ch.send(&config, &msg).await.map_err(|e| e.to_string())
    }
    .await;
    match sent {
        Ok(_) => Outcome::Sent(Some(id), kind),
        Err(e) => Outcome::Failed(Some(id), kind, e),
    }
}

/// Claims the due sends and tries each once; returns how many were tried. Safe on
/// several servers: a row is claimed by the update that returns it.
pub async fn sweep<C: ConnectionTrait>(db: &C, ring: &Keyring) -> Result<u64, DbErr> {
    let rows = db
        .query_all_raw(stmt(
            // The claim outlasts a whole batch (50 sends with retries and timeouts), so
            // another server never takes a row still being sent.
            "UPDATE notice_sends SET attempts = attempts + 1, \
               next_at = now() + interval '15 minutes' \
             WHERE id IN (SELECT id FROM notice_sends WHERE state = 'pending' AND next_at <= now() \
               ORDER BY next_at LIMIT $1 FOR UPDATE SKIP LOCKED) \
             RETURNING id, org_id, user_id, team_id, kind, args, link, attempts",
            vec![BATCH.into()],
        ))
        .await?;
    for row in &rows {
        let id: Uuid = row.try_get("", "id")?;
        let org_id: i64 = row.try_get("", "org_id")?;
        let attempts: i16 = row.try_get("", "attempts")?;
        let (state, channel, kind, error) = match send_one(db, ring, row).await {
            Outcome::Sent(c, k) => ("sent", c, k, None),
            Outcome::Off(why) => ("off", None, String::new(), Some(why.to_string())),
            Outcome::Failed(c, k, e) if attempts >= MAX_ATTEMPTS => ("failed", c, k, Some(e)),
            Outcome::Failed(c, k, e) => ("pending", c, k, Some(e)),
        };
        db.execute_raw(stmt(
            "UPDATE notice_sends SET state = $2, channel_id = $3, error = $4, \
               sent_at = CASE WHEN $2 = 'sent' THEN now() END, \
               next_at = now() + make_interval(mins => power(2, attempts - 1)::int) \
             WHERE id = $1",
            vec![
                id.into(),
                state.into(),
                channel.into(),
                error.clone().into(),
            ],
        ))
        .await?;
        if state != "off" {
            super::notify_journal::submit(NotifyDeliveryEntry {
                org_id,
                channel_id: channel.unwrap_or(Uuid::nil()),
                channel_kind: kind,
                template_id: None,
                source: "notice".into(),
                status: if state == "sent" {
                    DELIVERY_SENT
                } else {
                    DELIVERY_FAILED
                }
                .into(),
                error,
                ..Default::default()
            });
        }
    }
    Ok(rows.len() as u64)
}

/// The sweep, once a minute.
pub fn spawn(ctx: &AppContext) {
    let db = ctx.db.clone();
    let ring = match Keyring::from_config(&ctx.config) {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(error = %e, "notice sends off: no keyring");
            return;
        }
    };
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(60));
        loop {
            tick.tick().await;
            if let Err(e) = sweep(&db, &ring).await {
                tracing::warn!(error = %e, "notice send sweep failed");
            }
        }
    });
}

/// The notices told about `subject` (e.g. `proposal:<id>`) and their sends, newest
/// first: the bell of each member, their e-mail, the team's channel.
pub async fn of_subject<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    subject: &str,
) -> Result<Vec<pnex_core::notice::NoticeDelivery>, DbErr> {
    let rows = db
        .query_all_raw(stmt(
            "SELECT n.kind, 'app' AS via, coalesce(u.full_name, u.email) AS recipient, \
               CASE WHEN n.read_at IS NULL THEN 'unread' ELSE 'read' END AS state, \
               n.created_at, n.read_at AS done_at \
             FROM user_notices n JOIN users u ON u.id = n.user_id \
             WHERE n.org_id = $1 AND n.subject = $2 \
             UNION ALL \
             SELECT s.kind, CASE WHEN s.team_id IS NULL THEN 'email' ELSE 'team' END, \
               coalesce(u.full_name, u.email, t.name), s.state, s.created_at, s.sent_at \
             FROM notice_sends s LEFT JOIN users u ON u.id = s.user_id \
               LEFT JOIN iam_teams t ON t.id = s.team_id \
             WHERE s.org_id = $1 AND s.subject = $2 \
             ORDER BY created_at DESC LIMIT 200",
            vec![org_id.into(), subject.into()],
        ))
        .await?;
    let at = |r: &QueryResult, c: &str| {
        r.try_get::<Option<chrono::DateTime<chrono::FixedOffset>>>("", c)
            .ok()
            .flatten()
            .map(|d| d.to_rfc3339())
    };
    Ok(rows
        .iter()
        .map(|r| pnex_core::notice::NoticeDelivery {
            kind: r.try_get("", "kind").unwrap_or_default(),
            via: r.try_get("", "via").unwrap_or_default(),
            recipient: r.try_get("", "recipient").unwrap_or_default(),
            state: r.try_get("", "state").unwrap_or_default(),
            created_at: at(r, "created_at").unwrap_or_default(),
            done_at: at(r, "done_at"),
        })
        .collect())
}
