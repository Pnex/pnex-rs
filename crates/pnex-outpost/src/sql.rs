//! `sql.select`: one read on PostgreSQL. The rights of the database role are the real
//! guard (D1020); the session adds read-only, a time limit and a cap on the rows.

use std::time::Duration;

use futures_util::TryStreamExt;
use pnex_core::named_query::external::BoundSql;
use pnex_core::named_query::ParamKind;
use pnex_core::outposts::OutpostThing;
use serde_json::Value;
use sqlx::postgres::{PgArguments, PgConnectOptions, PgSslMode};
use sqlx::{Arguments, ConnectOptions, PgConnection};

use crate::policy::{Action, Database, Tls};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
pub(crate) const BYTES_MAX: usize = 1024 * 1024;

#[derive(Debug, Default)]
pub struct Rows {
    pub rows: Vec<Value>,
    pub truncated: bool,
    pub bytes: usize,
    /// What was looked at inside the target, when the source has parts to name.
    pub things: Vec<OutpostThing>,
}

impl Rows {
    /// Adds a row, or says that the answer stops here.
    pub fn push(&mut self, row: Value, max: usize) -> bool {
        let size = row.to_string().len();
        if self.rows.len() == max || self.bytes + size > BYTES_MAX {
            self.truncated = true;
            return false;
        }
        self.bytes += size;
        self.rows.push(row);
        true
    }
}

/// The text of the server can quote the data: only a code leaves this module.
fn code_of(e: sqlx::Error) -> &'static str {
    let state = e
        .as_database_error()
        .and_then(|d| d.code())
        .map(|c| c.to_string());
    tracing::warn!(sqlstate = state, "read refused by the source");
    match state.as_deref() {
        Some("57014") => "timeout",
        Some("42501" | "25006") => "denied_by_source",
        Some(s) if s.starts_with("28") => "credentials_refused",
        Some(_) => "query_invalid",
        None => "source_unreachable",
    }
}

async fn connect(
    target: &Database,
    action: &Action,
    id: &str,
) -> Result<PgConnection, &'static str> {
    // Read each time: a renewed password needs no restart.
    let password = crate::secret(&target.password_file)?;
    let username = match (&target.username, &target.username_file) {
        (Some(name), _) => name.clone(),
        (None, Some(file)) => crate::secret(file)?,
        (None, None) => return Err("credentials_unreadable"),
    };
    let timeout = format!("{}s", action.timeout_secs);
    let mut options = PgConnectOptions::new_without_pgpass()
        .host(&target.host)
        .port(target.port)
        .database(&target.database)
        .username(&username)
        .password(&password)
        .ssl_mode(match target.tls {
            Tls::Verify => PgSslMode::VerifyFull,
            Tls::Disable => PgSslMode::Disable,
        })
        // The logs of the database show which action ran.
        .application_name(&format!("pnex-outpost:{id}"))
        .options([
            ("default_transaction_read_only", "on"),
            ("statement_timeout", timeout.as_str()),
        ])
        .disable_statement_logging();
    if let Some(ca) = &target.ca_file {
        options = options.ssl_root_cert(ca);
    }
    tokio::time::timeout(CONNECT_TIMEOUT, options.connect())
        .await
        .map_err(|_| "source_unreachable")?
        .map_err(code_of)
}

/// Binds the checked values with the type of their parameter.
fn arguments(values: &[(ParamKind, Option<String>)]) -> Result<PgArguments, &'static str> {
    let mut args = PgArguments::default();
    for (kind, text) in values {
        let text = text.as_deref();
        match kind {
            ParamKind::Integer => args.add(text.and_then(|t| t.parse::<i64>().ok())),
            ParamKind::Number => args.add(text.and_then(|t| t.parse::<f64>().ok())),
            ParamKind::Date => args.add(text.and_then(|t| t.parse::<chrono::NaiveDate>().ok())),
            ParamKind::Timestamp => {
                args.add(text.and_then(|t| t.parse::<chrono::DateTime<chrono::Utc>>().ok()))
            }
            ParamKind::Uuid => args.add(text.and_then(|t| uuid::Uuid::parse_str(t).ok())),
            ParamKind::Text | ParamKind::Choice | ParamKind::Json | ParamKind::Table => {
                args.add(text.map(str::to_string))
            }
        }
        .map_err(|_| "param_invalid")?;
    }
    Ok(args)
}

async fn read(
    conn: &mut PgConnection,
    target: &Database,
    action: &Action,
    sql: &BoundSql,
) -> Result<Rows, &'static str> {
    let (replica, superuser): (bool, bool) = sqlx::query_as(
        "SELECT pg_is_in_recovery(), \
         (SELECT rolsuper FROM pg_catalog.pg_roles WHERE rolname = current_user)",
    )
    .fetch_one(&mut *conn)
    .await
    .map_err(code_of)?;
    if superuser {
        return Err("role_is_superuser");
    }
    if !replica && !target.allow_primary {
        return Err("target_is_primary");
    }
    let text = sql.text.trim_end().trim_end_matches(';');
    // A wrapped text is one statement, and PostgreSQL refuses a writing `WITH` in it.
    let wrapped = format!(
        "SELECT row_to_json(q)::text FROM ({text}\n) q LIMIT {}",
        action.max_rows + 1
    );
    let args = arguments(&sql.values)?;
    let mut stream =
        sqlx::query_scalar_with::<_, String, _>(sqlx::AssertSqlSafe(wrapped), args).fetch(conn);
    let mut out = Rows::default();
    while let Some(text) = stream.try_next().await.map_err(code_of)? {
        let row = serde_json::from_str(&text).map_err(|_| "query_invalid")?;
        if !out.push(row, action.max_rows) {
            break;
        }
    }
    Ok(out)
}

/// Plays one action. The connection lives as long as it.
pub async fn select(
    target: &Database,
    action: &Action,
    sql: &BoundSql,
    id: &str,
) -> Result<Rows, &'static str> {
    let mut conn = connect(target, action, id).await?;
    // The server stops first; this covers a connection that hangs.
    let limit = Duration::from_secs(action.timeout_secs + 5);
    tokio::time::timeout(limit, read(&mut conn, target, action, sql))
        .await
        .map_err(|_| "timeout")?
}
